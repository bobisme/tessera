/* Preloaded in a test. SIGTERM comes when the program has just accepted a
 * connection, before it can do anything with it. */
#define _GNU_SOURCE
#include <signal.h>
#include <sys/socket.h>
#include <sys/syscall.h>
#include <unistd.h>

int accept4(int listener, struct sockaddr *address, socklen_t *length, int flags)
{
    long connection = syscall(SYS_accept4, listener, address, length, flags);
    if (connection >= 0)
        raise(SIGTERM);
    return (int)connection;
}
