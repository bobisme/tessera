// Start a fresh small parent first: Linux counts the forking process's
// inherited pages in a child's high water mark, even across exec.
#define _GNU_SOURCE
#include <stdio.h>
#include <stdint.h>
#include <stdlib.h>
#include <sys/resource.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

static uint64_t ns(void) {
    struct timespec t;
    if (clock_gettime(CLOCK_MONOTONIC, &t)) abort();
    return (uint64_t)t.tv_sec * 1000000000 + t.tv_nsec;
}

int main(int argc, char **argv) {
    if (argc < 2) return 125;
    struct rusage usage;
    int status;
    uint64_t start = ns();
    pid_t pid = fork();
    if (pid == 0) {
        execvp(argv[1], argv+1);
        _exit(127);
    }
    if (pid < 0 || wait4(pid, &status, 0, &usage) < 0) abort();
    fprintf(stderr, "\nMEASURE %lu %ld\n", (unsigned long)(ns()-start), usage.ru_maxrss);
    return WIFEXITED(status) ? WEXITSTATUS(status) : 128 + WTERMSIG(status);
}
