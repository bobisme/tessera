#ifndef TESSERA_NATIVE_SCHEDULER_V1_H
#define TESSERA_NATIVE_SCHEDULER_V1_H

#include <stddef.h>
#include <stdint.h>

/* Private x86-64 native CPU ABI. Build scheduler_v1.rs once as a staticlib
 * (Rust 2024, panic=abort); link it with the machine object and launcher.
 * The launcher owns the opaque scope. Calls are exclusive, non-reentrant and
 * on its owner thread. Kernel and provider code must remain linked for the
 * invocation. Only trusted, verified synchronous kernels may be installed:
 * they cannot store borrowed words, dispatch effects, or call the scheduler.
 * Callers supply valid, non-overlapping input and output memory. */
typedef struct nc_task_scope_v1 nc_task_scope_v1;

enum nc_task_status_v1 {
    NC_TASK_OK, NC_TASK_INVALID, NC_TASK_LIMIT, NC_TASK_PENDING,
    NC_TASK_CANCELLED, NC_TASK_FAILED, NC_TASK_IDLE, NC_TASK_BLOCKED
};

enum nc_task_action_v1 {
    NC_TASK_FINISH, NC_TASK_YIELD, NC_TASK_SEND, NC_TASK_RECEIVE, NC_TASK_EFFECT
};

enum nc_task_inbox_v1 {
    NC_TASK_EMPTY, NC_TASK_SENT, NC_TASK_RECEIVED, NC_TASK_SEND_CLOSED,
    NC_TASK_RECEIVE_CLOSED, NC_TASK_EFFECT_DONE
};

enum nc_task_payload_v1 { NC_TASK_CAPTURE, NC_TASK_INBOX };
enum nc_task_close_v1 { NC_TASK_CLOSE_SEND, NC_TASK_CLOSE_RECEIVE };
enum nc_task_failure_kind_v1 {
    NC_TASK_BAD_KERNEL = 1, NC_TASK_KERNEL_FAILURE, NC_TASK_DENIED_EFFECT,
    NC_TASK_PROVIDER_FAILURE, NC_TASK_WORKER_FAILURE
};

/* Private machine ABI:
 * args = [pc, capture address, capture bytes, inbox tag, inbox address,
 *         inbox bytes, inbox word].
 * A status of 0 initializes out = [action, next pc or finish result,
 *         channel or effect capability bit index, payload selector,
 *         effect argument]. Unused fields are ignored.
 * A status of 1 initializes failure = [site, has lane (0 or 1), lane].
 * The inbox response stays until the next channel or effect response.
 * SEND_CLOSED includes the unsent payload. A blocked request is retried
 * by the runtime without calling the kernel again. The two input spans
 * are read-only, and their addresses expire on return from this call. */
typedef uint32_t (*nc_task_kernel_v1)(const uint64_t args[7],
                                    uint64_t out[5], uint64_t failure[3]);

/* Invoked on the scope owner in dispatch order, only for delegated bits.
 * The integrating launcher still owns authorization and provider diagnostics.
 * A nonzero provider status fails the child and is carried as the site word.
 * The borrowed payload is valid only for this call. */
typedef uint32_t (*nc_task_effect_v1)(void *context, uint64_t task,
    uint64_t capability, uint64_t argument, const uint8_t *payload,
    size_t length, uint64_t *out);

typedef struct nc_task_failure_record_v1 {
    uint64_t task, kind, site, has_lane, lane;
} nc_task_failure_record_v1;

/* NULL on invalid worker count (1..64) or exhausted scope identities. */
nc_task_scope_v1 *nc_task_new_v1(size_t workers, uint64_t rights);
/* Consumes the handle and all unjoined roots. NULL is a no-op. */
void nc_task_free_v1(nc_task_scope_v1 *scope);
/* Copies initialized bytes (up to 1 MiB) into an immutable capture. Rights
 * are intersected with the scope ceiling. A scope permits 256 spawns.
 * Out parameters change only on OK. */
uint32_t nc_task_spawn_v1(nc_task_scope_v1 *scope, nc_task_kernel_v1 kernel,
    uint64_t pc, const uint8_t *capture, size_t length, uint64_t rights,
    uint64_t *task);
/* Up to 4096 channels per scope, each with capacity 1..4096. */
uint32_t nc_task_channel_v1(nc_task_scope_v1 *scope, size_t capacity, uint64_t *channel);
uint32_t nc_task_close_v1(nc_task_scope_v1 *scope, uint64_t channel, uint32_t direction);
uint32_t nc_task_cancel_v1(nc_task_scope_v1 *scope, uint64_t task);
/* Non-driving. PENDING leaves the ticket live; OK and CANCELLED consume it. */
uint32_t nc_task_join_v1(nc_task_scope_v1 *scope, uint64_t task, uint64_t *value);
/* Drives at most one wave. OK means progress; IDLE means no live tasks;
 * BLOCKED means a live channel wait with no runnable task. Workers join
 * before publication. Results and requests commit in dispatch order; a
 * failure suppresses later requests, discards unjoined results and drains
 * queued/parked payloads. Terminal FAILED can be queried until free. */
uint32_t nc_task_step_v1(nc_task_scope_v1 *scope, nc_task_effect_v1 effect, void *context);
/* Index 0 is the primary failure; later entries are failures from
 * already-started workers in stable task order. IDLE means no such record. */
uint32_t nc_task_failure_v1(const nc_task_scope_v1 *scope, size_t index,
                           nc_task_failure_record_v1 *out);

#endif
