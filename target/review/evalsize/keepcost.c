// keepcost FILE CHUNK KEEP_MB: read a file in chunks as a native program does, and keep copies up to KEEP_MB, dropped when it is more.
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/resource.h>
#include <time.h>
#include <unistd.h>
static double now(void) { struct timespec t; clock_gettime(CLOCK_MONOTONIC, &t); return t.tv_sec * 1e3 + t.tv_nsec / 1e6; }
int main(int argc, char **argv) {
    size_t chunk = strtoull(argv[2], 0, 10), most = strtoull(argv[3], 0, 10) << 20, kept = 0, n = 0, room = 0, lines = 0;
    char **list = 0;
    int fd = open(argv[1], O_RDONLY), keeping = most != 0;
    double start = now();
    for (;;) {
        char *own = malloc(chunk);
        ssize_t got = read(fd, own, chunk);
        if (got <= 0) break;
        if (keeping) {
            if (kept + got > most) {
                for (size_t i = 0; i < n; i++) free(list[i]);
                keeping = 0;
            } else {
                if (n == room) list = realloc(list, (room = room ? room * 2 : 16) * sizeof *list);
                memcpy(list[n++] = malloc(got), own, got);
                kept += got;
            }
        }
        for (char *p = own; (p = memchr(p, '\n', own + got - p)); p++) lines++;
        free(own);
    }
    struct rusage u;
    double end = now();
    getrusage(RUSAGE_SELF, &u);
    printf("%.1f %ld %zu\n", end - start, u.ru_maxrss, lines);
}
