// Precompiled once per input format. Read admitted values outside the timed loop.
#define _POSIX_C_SOURCE 200809L
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <inttypes.h>

extern int kernel(const void *, size_t, uint64_t *);

static uint64_t ns(void) {
    struct timespec t;
    if (clock_gettime(CLOCK_MONOTONIC, &t)) abort();
    return (uint64_t)t.tv_sec * 1000000000 + t.tv_nsec;
}

int main(int argc, char **argv) {
    char *line = NULL;
    size_t cap = 0;
    ssize_t bytes = getline(&line, &cap, stdin);
    if (bytes < 0) return 2;
    if (bytes && line[bytes-1] == '\n') line[--bytes] = 0;
    size_t n = 0;
#ifdef FIELDS
    void *data = line;
    for (; n < (size_t)bytes; n++)
        if (line[n] < 32 || line[n] > 126) return 2;
#else
    size_t capacity = 256;
    int64_t *data = malloc(capacity * sizeof *data);
    if (!data) abort();
    for (char *word = strtok(line, " "); word; word = strtok(NULL, " ")) {
        if (n == capacity) {
            capacity *= 2;
            data = realloc(data, capacity * sizeof *data);
            if (!data) abort();
        }
        char *end;
#ifdef ENERGY
        double value = strtod(word, &end);
        memcpy(data+n, &value, sizeof value);
#else
        data[n] = strtoll(word, &end, 10);
#endif
        if (*end) return 2;
        n++;
    }
#endif
    uint64_t result = 0;
    if (kernel(data, n, &result)) {
        fputs("overflow\n", stderr);
        return 1;
    }
    if (argc == 2 && !strcmp(argv[1], "--bench")) {
        uint64_t calls = 0, start = ns(), elapsed;
        do {
            for (int i = 0; i < 32; ++i)
                if (kernel(data, n, &result)) abort();
            calls += 32;
            elapsed = ns() - start;
        } while (elapsed < 30000000);
        fprintf(stderr, "%.3f\n", (double)elapsed/calls);
    }
#ifdef ENERGY
    double f;
    memcpy(&f, &result, sizeof f);
    printf("⟨result: %.0f⟩\n", f);
#elif defined FIELDS
    printf("⟨result: Ok(%" PRIu64 ")⟩\n", result);
#else
    printf("⟨result: %" PRId64 "⟩\n", (int64_t)result);
    free(data);
#endif
#ifdef ENERGY
    free(data);
#endif
    free(line);
    return 0;
}
