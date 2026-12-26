/* Preloaded in tests. The wall clock starts at FAKE_WALL="SECONDS NANOS" and
 * advances by one nanosecond with each reading. The monotonic clock starts at
 * FAKE_MONOTONIC="SECONDS NANOS STEP BACK". It advances when the program sleeps,
 * which takes no real time, and by STEP, which can be negative, after each
 * reading. If BACK is there, every reading shows the beginning again once the
 * clock has moved by so many nanoseconds. A reading of the wall clock moves it
 * by FAKE_WORK nanoseconds, which stands for work. A clock without its variable
 * is the real one.
 *
 * Each event appends to the file FAKE_LOG: "r" for a reading of the wall
 * clock, "m" for one of the monotonic clock, "s" and the nanoseconds for a
 * sleep, and "w" for a write to stdout. A wait for descriptors with a limit is
 * a sleep if none is ready, as in programs that a signal can wake.
 *
 * SIGTERM comes when the monotonic clock has moved by FAKE_SIGNAL nanoseconds,
 * and again at each further number there. The numbers must not fall. A handler
 * reads the time of its signal, also during work, which goes on afterwards. */
#define _GNU_SOURCE
#include <fcntl.h>
#include <poll.h>
#include <signal.h>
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

static struct timespec monotonic, beginning;
static long long step, back;

/* How far the monotonic clock has moved. */
static long long moved(void)
{
    return (long long)(monotonic.tv_sec - beginning.tv_sec) * SECOND
        + (monotonic.tv_nsec - beginning.tv_nsec);
}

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
        step = strtoll(end, &end, 10);
        back = strtoll(end, NULL, 10);
        beginning = monotonic;
    }
    return 1;
}

/* Let the monotonic clock run for the nanoseconds that are left. Stop early to
 * send a signal and return 1. */
static int pass(long long *left, int sleeps)
{
    /* The signals that have not come yet. */
    static const char *next;
    static int started;
    char text[64], *rest = NULL;
    long long until = 0;
    int comes;
    if (!started) {
        started = 1;
        next = getenv("FAKE_SIGNAL");
    }
    if (next)
        until = strtoll(next, &rest, 10);
    comes = next && rest != next;
    if (comes) {
        until -= moved();
        if (until < 0)
            until = 0;
        comes = until <= *left;
    }
    if (!comes)
        until = *left;
    if (sleeps && until) {
        snprintf(text, sizeof text, "s%lld", until);
        note(text);
    }
    advance(&monotonic, until / SECOND, until % SECOND);
    *left -= until;
    if (comes) {
        next = rest;
        raise(SIGTERM);
    }
    return comes;
}

int clock_gettime(clockid_t id, struct timespec *t)
{
    static long calls;
    char *end;
    const char *text = getenv("FAKE_WALL");
    if (id == CLOCK_MONOTONIC && faked()) {
        note("m");
        *t = back && moved() >= back ? beginning : monotonic;
        advance(&monotonic, 0, step);
        return 0;
    }
    if (id != CLOCK_REALTIME || !text)
        return (int)syscall(SYS_clock_gettime, id, t);
    note("r");
    t->tv_sec = strtoll(text, &end, 10);
    t->tv_nsec = strtol(end, NULL, 10);
    advance(t, 0, calls++);
    if (faked() && getenv("FAKE_WORK")) {
        long long work = strtoll(getenv("FAKE_WORK"), NULL, 10);
        while (pass(&work, 0))
            ;
    }
    return 0;
}

int clock_nanosleep(clockid_t id, int flags, const struct timespec *t, struct timespec *left)
{
    long long nanos = (long long)t->tv_sec * SECOND + t->tv_nsec;
    /* Rust sleeps for a duration, never until a time of its own choice. */
    if (!faked() || flags)
        return syscall(SYS_clock_nanosleep, id, flags, t, left) ? 22 : 0;
    if (!nanos)
        note("s0");
    while (pass(&nanos, 1))
        ;
    return 0;
}

int nanosleep(const struct timespec *t, struct timespec *left)
{
    return clock_nanosleep(CLOCK_MONOTONIC, 0, t, left);
}

int ppoll(struct pollfd *watched, nfds_t count, const struct timespec *limit, const sigset_t *mask)
{
    /* The kernel writes to the limit, and its signal sets have 8 bytes. */
    struct timespec given = {0, 0};
    int ready;
    long long nanos = limit ? (long long)limit->tv_sec * SECOND + limit->tv_nsec : 0;
    if (limit && !faked())
        given = *limit;
    ready = (int)syscall(SYS_ppoll, watched, count, limit ? &given : NULL, mask, 8);
    /* A handler can have made a descriptor ready. */
    while (ready == 0 && limit && faked() && pass(&nanos, 1)) {
        struct timespec none = {0, 0};
        ready = (int)syscall(SYS_ppoll, watched, count, &none, mask, 8);
    }
    return ready;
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
