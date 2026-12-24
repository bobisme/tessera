/* Preloaded in tests. The wall clock starts at FAKE_WALL="SECONDS NANOS" and
 * advances by one nanosecond with each reading. The monotonic clock starts at
 * FAKE_MONOTONIC="SECONDS NANOS STEP". It advances when the program sleeps,
 * which takes no real time, and by STEP, which can be negative, after each
 * reading. A reading of the wall clock moves it by FAKE_WORK nanoseconds, which
 * stands for work. A clock without its variable is the real one.
 *
 * Each event appends to the file FAKE_LOG: "r" for a reading of the wall
 * clock, "m" for one of the monotonic clock, "s" and the nanoseconds for a
 * sleep, and "w" for a write to stdout. */
#define _GNU_SOURCE
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/syscall.h>
#include <sys/uio.h>
#include <time.h>
#include <unistd.h>

#define SECOND 1000000000

static void note(const char *text)
{
    const char *path = getenv("FAKE_LOG");
    if (!path)
        return;
    int file = open(path, O_WRONLY | O_CREAT | O_APPEND | O_CLOEXEC, 0600);
    syscall(SYS_write, file, text, strlen(text));
    close(file);
}

static void advance(struct timespec *t, long long seconds, long long nanos)
{
    nanos += t->tv_nsec;
    t->tv_sec += seconds + nanos / SECOND;
    t->tv_nsec = nanos % SECOND;
    if (t->tv_nsec < 0) {
        t->tv_nsec += SECOND;
        t->tv_sec--;
    }
}

static struct timespec monotonic;
static long long step;

/* Whether the monotonic clock is faked. */
static int faked(void)
{
    static int started;
    const char *text = getenv("FAKE_MONOTONIC");
    if (!text)
        return 0;
    if (!started) {
        char *end;
        started = 1;
        monotonic.tv_sec = strtoll(text, &end, 10);
        monotonic.tv_nsec = strtol(end, &end, 10);
        step = strtoll(end, NULL, 10);
    }
    return 1;
}

int clock_gettime(clockid_t id, struct timespec *t)
{
    static long calls;
    char *end;
    const char *text = getenv("FAKE_WALL");
    if (id == CLOCK_MONOTONIC && faked()) {
        note("m");
        *t = monotonic;
        advance(&monotonic, 0, step);
        return 0;
    }
    if (id != CLOCK_REALTIME || !text)
        return (int)syscall(SYS_clock_gettime, id, t);
    note("r");
    t->tv_sec = strtoll(text, &end, 10);
    t->tv_nsec = strtol(end, NULL, 10);
    advance(t, 0, calls++);
    if (faked() && getenv("FAKE_WORK"))
        advance(&monotonic, 0, strtoll(getenv("FAKE_WORK"), NULL, 10));
    return 0;
}

int clock_nanosleep(clockid_t id, int flags, const struct timespec *t, struct timespec *left)
{
    char text[64];
    /* Rust sleeps for a duration, never until a time of its own choice. */
    if (!faked() || flags)
        return syscall(SYS_clock_nanosleep, id, flags, t, left) ? 22 : 0;
    snprintf(text, sizeof text, "s%lld", (long long)t->tv_sec * SECOND + t->tv_nsec);
    note(text);
    advance(&monotonic, t->tv_sec, t->tv_nsec);
    return 0;
}

int nanosleep(const struct timespec *t, struct timespec *left)
{
    return clock_nanosleep(CLOCK_MONOTONIC, 0, t, left);
}

ssize_t write(int file, const void *bytes, size_t count)
{
    if (file == 1)
        note("w");
    return syscall(SYS_write, file, bytes, count);
}

ssize_t writev(int file, const struct iovec *parts, int count)
{
    if (file == 1)
        note("w");
    return syscall(SYS_writev, file, parts, count);
}
