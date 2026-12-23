/* Preloaded in tests. The wall clock starts at FAKE_WALL="SECONDS NANOS" and
 * advances by one nanosecond with each reading. Each reading and each write to
 * stdout appends a letter to the file FAKE_LOG. */
#define _GNU_SOURCE
#include <fcntl.h>
#include <stdlib.h>
#include <sys/syscall.h>
#include <sys/uio.h>
#include <time.h>
#include <unistd.h>

static void note(const char *letter)
{
    const char *path = getenv("FAKE_LOG");
    if (!path)
        return;
    int file = open(path, O_WRONLY | O_CREAT | O_APPEND | O_CLOEXEC, 0600);
    syscall(SYS_write, file, letter, 1);
    close(file);
}

int clock_gettime(clockid_t id, struct timespec *t)
{
    static long calls;
    char *end;
    const char *text = getenv("FAKE_WALL");
    if (id != CLOCK_REALTIME || !text)
        return (int)syscall(SYS_clock_gettime, id, t);
    note("r");
    t->tv_sec = strtoll(text, &end, 10);
    t->tv_nsec = strtol(end, NULL, 10) + calls++;
    if (t->tv_nsec >= 1000000000) {
        t->tv_nsec -= 1000000000;
        t->tv_sec++;
    }
    return 0;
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
