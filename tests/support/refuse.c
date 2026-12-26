// Refuses one allocation, counted from the line "armed".
#define _GNU_SOURCE
#include <errno.h>
#include <stdlib.h>
#include <string.h>
#include <sys/syscall.h>
#include <unistd.h>
extern void *__libc_malloc(size_t);
extern void *__libc_calloc(size_t, size_t);
extern void *__libc_realloc(void *, size_t);
extern void *__libc_memalign(size_t, size_t);
static long left = -1;
static int refuse(void) {
    if (left < 0 || left--) return 0;
    errno = ENOMEM;
    return 1;
}
void *malloc(size_t n) { return refuse() ? 0 : __libc_malloc(n); }
void *calloc(size_t n, size_t m) { return refuse() ? 0 : __libc_calloc(n, m); }
void *realloc(void *p, size_t n) { return refuse() ? 0 : __libc_realloc(p, n); }
void *aligned_alloc(size_t a, size_t n) { return refuse() ? 0 : __libc_memalign(a, n); }
int posix_memalign(void **p, size_t a, size_t n) {
    if (refuse()) return ENOMEM;
    *p = __libc_memalign(a, n);
    return *p ? 0 : ENOMEM;
}
ssize_t write(int file, const void *bytes, size_t n) {
    if (n > 4 && !memcmp(bytes, "armed", 5)) left = atol(getenv("REFUSE"));
    return syscall(SYS_write, file, bytes, n);
}
