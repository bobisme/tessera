// older-kernel PROGRAM ARGS: run a program as on Linux before 7.2, where
// openat2 answers EINVAL to OPENAT2_REGULAR. `older-kernel --none PROGRAM ARGS`
// answers ENOSYS to every openat2, as before 5.6. With `--denied` the flag gets
// EPERM, which no kernel answers. `older-kernel --move CALL ONE OTHER PROGRAM
// ARGS` renames ONE to OTHER just before that openat2, counted from 1, or
// exchanges them if both exist. Other calls are not changed.
//
// A seccomp filter asks this process about each openat2, also for children
// and whatever their environment and libraries are.
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <linux/filter.h>
#include <linux/seccomp.h>
#include <poll.h>
#include <signal.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/prctl.h>
#include <sys/socket.h>
#include <sys/syscall.h>
#include <sys/uio.h>
#include <sys/wait.h>
#include <unistd.h>

static int pass(int socket, int fd) {
    char byte = 0, space[CMSG_SPACE(sizeof(int))] = {0};
    struct iovec io = {&byte, 1};
    struct msghdr m = {.msg_iov = &io, .msg_iovlen = 1, .msg_control = space, .msg_controllen = sizeof space};
    if (fd < 0) {
        if (recvmsg(socket, &m, MSG_CMSG_CLOEXEC) != 1 || !CMSG_FIRSTHDR(&m)) return -1;
        memcpy(&fd, CMSG_DATA(CMSG_FIRSTHDR(&m)), sizeof fd);
        return fd;
    }
    struct cmsghdr *c = CMSG_FIRSTHDR(&m);
    c->cmsg_level = SOL_SOCKET;
    c->cmsg_type = SCM_RIGHTS;
    c->cmsg_len = CMSG_LEN(sizeof fd);
    memcpy(CMSG_DATA(c), &fd, sizeof fd);
    return sendmsg(socket, &m, 0) == 1 ? 0 : -1;
}

static int stop(const char *what) {
    perror(what);
    return 125;
}

static void ended(int signal) { (void)signal; }

int main(int count, char **words) {
    int none = count > 2 && !strcmp(words[1], "--none");
    int denied = count > 2 && !strcmp(words[1], "--denied");
    int move = count > 5 && !strcmp(words[1], "--move") ? atoi(words[2]) : 0;
    char **program = words + 1 + (none || denied) + (move ? 4 : 0);
    int pair[2];
    if (socketpair(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0, pair)) return stop("socketpair");
    // Without SA_RESTART, the end of the program ends the wait below.
    sigset_t held, before;
    sigemptyset(&held);
    sigaddset(&held, SIGCHLD);
    sigprocmask(SIG_BLOCK, &held, &before);
    struct sigaction on_end = {.sa_handler = ended};
    sigaction(SIGCHLD, &on_end, NULL);

    pid_t child = fork();
    if (child < 0) return stop("fork");
    if (!child) {
        signal(SIGCHLD, SIG_DFL);
        sigprocmask(SIG_SETMASK, &before, NULL);
        prctl(PR_SET_PDEATHSIG, SIGKILL);
        struct sock_filter rules[] = {
            BPF_STMT(BPF_LD | BPF_W | BPF_ABS, offsetof(struct seccomp_data, nr)),
            BPF_JUMP(BPF_JMP | BPF_JEQ | BPF_K, SYS_openat2, 0, 1),
            BPF_STMT(BPF_RET | BPF_K, SECCOMP_RET_USER_NOTIF),
            BPF_STMT(BPF_RET | BPF_K, SECCOMP_RET_ALLOW),
        };
        struct sock_fprog filter = {sizeof rules / sizeof *rules, rules};
        if (prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0)) return stop("no_new_privs");
        int asks = syscall(SYS_seccomp, SECCOMP_SET_MODE_FILTER, SECCOMP_FILTER_FLAG_NEW_LISTENER, &filter);
        if (asks < 0) return stop("seccomp");
        if (pass(pair[1], asks)) return stop("sendmsg");
        close(asks);
        execvp(program[0], program);
        return stop(program[0]);
    }
    close(pair[1]);
    int asks = pass(pair[0], -1), status;
    while (waitpid(child, &status, WNOHANG) == 0) {
        struct pollfd ready = {asks, POLLIN, 0};
        if (ppoll(&ready, asks >= 0, NULL, &before) != 1 || !(ready.revents & POLLIN)) continue;
        struct seccomp_notif ask = {0};
        if (ioctl(asks, SECCOMP_IOCTL_NOTIF_RECV, &ask)) continue;
        if (move && !--move && renameat2(AT_FDCWD, words[3], AT_FDCWD, words[4], RENAME_EXCHANGE)
            && rename(words[3], words[4])) return stop("rename");
        struct seccomp_notif_resp answer = {.id = ask.id, .error = none ? -ENOSYS : denied ? -EPERM : -EINVAL};
        uint64_t flags = 0;
        struct iovec here = {&flags, sizeof flags}, there = {(void *)(uintptr_t)ask.data.args[2], sizeof flags};
        if (!none) {
            // An unreadable pointer is left to the kernel, too.
            process_vm_readv(ask.pid, &here, 1, &there, 1, 0);
            if (!(flags >> 32)) {
                answer.error = 0;
                answer.flags = SECCOMP_USER_NOTIF_FLAG_CONTINUE;
            }
        }
        ioctl(asks, SECCOMP_IOCTL_NOTIF_SEND, &answer);
    }
    if (WIFSIGNALED(status)) {
        signal(WTERMSIG(status), SIG_DFL);
        raise(WTERMSIG(status));
    }
    return WIFEXITED(status) ? WEXITSTATUS(status) : 125;
}
