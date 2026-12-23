/* LD_PRELOAD: live and peak heap bytes, and a line for each allocation, resize or release of 8 MiB or more.
 * TRACE_OUT names the report. Live bytes are the sizes asked for, not pages touched. */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <fcntl.h>
#include <malloc.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#define BIG (8u << 20)
static void *(*m)(size_t), *(*c)(size_t, size_t), *(*r)(void *, size_t), *(*al)(size_t, size_t);
static int (*pm)(void **, size_t, size_t);
static void (*f)(void *);
static long live, peak, calls, count;
static int out = -1;
static char early[65536];
static size_t early_used;
static void init(void) {
  if (m) return;
  c = dlsym(RTLD_NEXT, "calloc"); r = dlsym(RTLD_NEXT, "realloc"); f = dlsym(RTLD_NEXT, "free");
  pm = dlsym(RTLD_NEXT, "posix_memalign"); al = dlsym(RTLD_NEXT, "aligned_alloc"); m = dlsym(RTLD_NEXT, "malloc");
  const char *p = getenv("TRACE_OUT");
  if (p) out = open(p, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0644);
}
static int is_early(void *p) { return (char *)p >= early && (char *)p < early + sizeof early; }
static long rss(void) {
  char b[128]; int fd = open("/proc/self/statm", O_RDONLY); long a = 0, s = 0;
  if (fd < 0) return 0;
  ssize_t n = read(fd, b, sizeof b - 1); close(fd);
  if (n > 0) { b[n] = 0; sscanf(b, "%ld %ld", &a, &s); }
  return s * 4096 >> 20;
}
static void note(const char *what, size_t old, size_t new) {
  live += (long)new - (long)old; calls++;
  if (live > peak) peak = live;
  if ((old >= BIG || new >= BIG) && out >= 0 && count++ < 4000) {
    char b[160]; int n = snprintf(b, sizeof b, "%-8s %6zu -> %6zu MiB  live %6ld MiB  rss %6ld MiB\n", what, old >> 20, new >> 20, live >> 20, rss());
    if (write(out, b, n) < 0) {}
  }
}
void *malloc(size_t n) { init(); void *p = m(n); if (p) note("alloc", 0, malloc_usable_size(p)); return p; }
void *calloc(size_t a, size_t b) {
  if (!c) { size_t n = (a * b + 15) & ~15ul; void *p = early + early_used; early_used += n; return p; }
  void *p = c(a, b); if (p) note("zeroed", 0, malloc_usable_size(p)); return p;
}
void *realloc(void *q, size_t n) {
  init(); size_t old = q ? malloc_usable_size(q) : 0; void *p = r(q, n);
  if (p) note("resize", old, malloc_usable_size(p)); return p;
}
int posix_memalign(void **p, size_t a, size_t n) { init(); int e = pm(p, a, n); if (!e) note("aligned", 0, malloc_usable_size(*p)); return e; }
void *aligned_alloc(size_t a, size_t n) { init(); void *p = al(a, n); if (p) note("aligned", 0, malloc_usable_size(p)); return p; }
void free(void *p) { if (!p || is_early(p)) return; init(); note("free", malloc_usable_size(p), 0); f(p); }
__attribute__((destructor)) static void end(void) {
  char b[128]; int n = snprintf(b, sizeof b, "END peak live %ld MiB, live %ld MiB, calls %ld\n", peak >> 20, live >> 20, calls);
  if (out >= 0 && write(out, b, n) < 0) {}
}
