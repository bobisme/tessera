#define _POSIX_C_SOURCE 200809L
#include "scheduler_v1.h"
#include <assert.h>
#include <pthread.h>
#include <string.h>

extern uint32_t tessera_fn_0(const uint64_t *, uint64_t *, uint64_t *);
extern uint32_t tessera_fn_1(const uint64_t *, uint64_t *, uint64_t *);
extern uint32_t tessera_fn_2(const uint64_t *, uint64_t *, uint64_t *);

static const uint8_t text[] = "\xc3\xa9\xf0\x9f\x98\x80";
static pthread_barrier_t barrier;
static int rendezvous;
static pthread_t owner;

/* Tests only: both worker calls must reach the loan before either reads it.
 * The serial run uses the identical machine object with the hook disabled. */
uint32_t nc_task_probe_loan_v1(const uint64_t *args, uint64_t *out, uint64_t *failure) {
    (void)failure;
    if (rendezvous) {
        assert(!pthread_equal(owner, pthread_self()));
        int status = pthread_barrier_wait(&barrier);
        assert(status == 0 || status == PTHREAD_BARRIER_SERIAL_THREAD);
    }
    assert(args[1] == sizeof(text) - 1);
    assert(memcmp((const void *)(uintptr_t)args[0], text, sizeof(text) - 1) == 0);
    out[0] = args[1];
    return 0;
}

static uint64_t spawn(nc_task_scope_v1 *scope, nc_task_kernel_v1 entry, uint64_t pc) {
    uint64_t task;
    /* A stack copy is overwritten before the first poll; the runtime owns
     * its own payload, so no caller stack loan can survive spawn. */
    uint8_t payload[sizeof(text)];
    memcpy(payload, text, sizeof(text));
    assert(nc_task_spawn_v1(scope, entry, pc, payload, sizeof(text) - 1, 1, &task)
           == NC_TASK_OK);
    memset(payload, 0, sizeof(payload));
    return task;
}

static void channel_replay(size_t width, int cancel_sender) {
    nc_task_scope_v1 *scope = nc_task_new_v1(width, 1);
    assert(scope != NULL);
    uint64_t channel, value = UINT64_MAX;
    assert(nc_task_channel_v1(scope, 1, &channel) == NC_TASK_OK);
    uint64_t producer = spawn(scope, tessera_fn_0, channel);
    assert(nc_task_step_v1(scope, NULL, NULL) == NC_TASK_OK);
    assert(nc_task_step_v1(scope, NULL, NULL) == NC_TASK_OK);
    assert(nc_task_step_v1(scope, NULL, NULL) == NC_TASK_BLOCKED);
    assert(nc_task_join_v1(scope, producer, &value) == NC_TASK_PENDING);
    assert(value == UINT64_MAX);
    if (cancel_sender) {
        assert(nc_task_cancel_v1(scope, producer) == NC_TASK_OK);
        assert(nc_task_join_v1(scope, producer, &value) == NC_TASK_CANCELLED);
        assert(value == UINT64_MAX);
        uint64_t consumer = spawn(scope, tessera_fn_1, channel);
        assert(nc_task_step_v1(scope, NULL, NULL) == NC_TASK_OK);
        assert(nc_task_step_v1(scope, NULL, NULL) == NC_TASK_OK);
        assert(nc_task_join_v1(scope, consumer, &value) == NC_TASK_OK);
    } else {
        assert(nc_task_close_v1(scope, channel, NC_TASK_CLOSE_RECEIVE) == NC_TASK_OK);
        assert(nc_task_step_v1(scope, NULL, NULL) == NC_TASK_OK);
        assert(nc_task_step_v1(scope, NULL, NULL) == NC_TASK_OK);
        assert(nc_task_join_v1(scope, producer, &value) == NC_TASK_OK);
    }
    assert(value == sizeof(text) - 1);
    assert(nc_task_step_v1(scope, NULL, NULL) == NC_TASK_IDLE);
    nc_task_free_v1(scope);
}

static void parallel_cancel(void) {
    nc_task_scope_v1 *scope = nc_task_new_v1(2, 0);
    assert(scope != NULL);
    uint64_t channel, value = UINT64_MAX;
    assert(nc_task_channel_v1(scope, 1, &channel) == NC_TASK_OK);
    uint64_t first = spawn(scope, tessera_fn_0, channel);
    uint64_t second = spawn(scope, tessera_fn_0, channel);
    assert(pthread_barrier_init(&barrier, NULL, 2) == 0);
    rendezvous = 1;
    assert(nc_task_step_v1(scope, NULL, NULL) == NC_TASK_OK);
    rendezvous = 0;
    assert(pthread_barrier_destroy(&barrier) == 0);
    assert(nc_task_cancel_v1(scope, second) == NC_TASK_OK);
    assert(nc_task_join_v1(scope, second, &value) == NC_TASK_CANCELLED);
    assert(value == UINT64_MAX);
    assert(nc_task_close_v1(scope, channel, NC_TASK_CLOSE_SEND) == NC_TASK_OK);
    uint64_t reader = spawn(scope, tessera_fn_1, channel);
    assert(nc_task_step_v1(scope, NULL, NULL) == NC_TASK_OK);
    assert(nc_task_step_v1(scope, NULL, NULL) == NC_TASK_OK);
    assert(nc_task_join_v1(scope, first, &value) == NC_TASK_OK);
    assert(value == sizeof(text) - 1);
    assert(nc_task_join_v1(scope, reader, &value) == NC_TASK_OK);
    assert(value == sizeof(text) - 1);
    assert(nc_task_step_v1(scope, NULL, NULL) == NC_TASK_IDLE);
    nc_task_free_v1(scope);
}

static uint32_t record(void *context, uint64_t task, uint64_t capability, uint64_t argument,
                       const uint8_t *payload, size_t length, uint64_t *out) {
    (void)task;
    assert(pthread_equal(owner, pthread_self()));
    assert(capability == 0 && argument == 0);
    assert(length == sizeof(text) - 1 && memcmp(payload, text, length) == 0);
    ++*(int *)context;
    *out = 17;
    return 0;
}

static void failure_replay(size_t width, int effect_first) {
    nc_task_scope_v1 *scope = nc_task_new_v1(width, 1);
    assert(scope != NULL);
    if (effect_first)
        spawn(scope, tessera_fn_2, 0);
    uint64_t child = spawn(scope, tessera_fn_2, 2);
    if (!effect_first)
        spawn(scope, tessera_fn_2, 0);
    rendezvous = width > 1;
    if (rendezvous)
        assert(pthread_barrier_init(&barrier, NULL, 2) == 0);
    int effects = 0;
    if (width == 1 && effect_first)
        assert(nc_task_step_v1(scope, record, &effects) == NC_TASK_OK);
    assert(nc_task_step_v1(scope, record, &effects) == NC_TASK_FAILED);
    if (rendezvous)
        assert(pthread_barrier_destroy(&barrier) == 0);
    rendezvous = 0;
    assert(effects == effect_first);
    nc_task_failure_record_v1 failure;
    assert(nc_task_failure_v1(scope, 0, &failure) == NC_TASK_OK);
    assert(failure.task == child && failure.kind == NC_TASK_KERNEL_FAILURE);
    assert(failure.site == 0 && failure.has_lane == 1 && failure.lane == sizeof(text) - 1);
    assert(nc_task_failure_v1(scope, 1, &failure) == NC_TASK_IDLE);
    assert(nc_task_step_v1(scope, record, &effects) == NC_TASK_FAILED);
    assert(effects == effect_first);
    nc_task_free_v1(scope);
}

int main(void) {
    owner = pthread_self();
    for (size_t width = 1; width <= 2; ++width) {
        channel_replay(width, 1);
        channel_replay(width, 0);
        failure_replay(width, 0);
        failure_replay(width, 1);
    }
    parallel_cancel();
    return 0;
}
