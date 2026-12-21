#include "native_call_v1.h"

#include <assert.h>
#include <stdio.h>
#include <string.h>

static const NcRequest base = NC_REQUEST(NC_FIXTURE_REQUIRED);
static const NcRequest with_owned = NC_REQUEST(NC_FIXTURE_REQUIRED | NC_OWNED_RESULT);
static const NcDestination owned = {.mode = NC_OWNED};

static NcFixtureArgs matrix(const int64_t *data, size_t bytes) {
    /* Embedded NUL followed by a multi-byte character; no trailing NUL. */
    static const uint8_t label[] = {'a', 0, 0xc3, 0xa9};
    return (NcFixtureArgs){
        .array = {.data = data, .bytes = bytes, .kind = NC_I64, .rank = 2,
                  .shape = {2, 3}, .strides = {3, 1}},
        .label = {.data = label, .len = sizeof(label), .kind = NC_UTF8},
        .probe = {.bits = UINT64_C(0x80000000), .kind = NC_F32},
    };
}

static void transport(NcReply reply, uint32_t detail) {
    assert(reply.code == NC_ABI_ERROR && reply.detail == detail);
    assert(reply.result_len == 0 && reply.result_owner == 0);
    assert(reply.diagnostic_len == 0 && reply.diagnostic_owner == 0);
}

static void success(NcReply reply, size_t bytes, int has_owner) {
    assert(reply.code == NC_OK && reply.detail == 0);
    assert(reply.result_len == bytes && (reply.result_owner != 0) == has_owner);
    assert(reply.diagnostic_len == 0 && reply.diagnostic_owner == 0);
}

static void negotiation(void) {
    assert(nc_negotiate_v1(&base, sizeof(base)) == NC_OK);
    assert(nc_negotiate_v1(&base, sizeof(base) - 1) == NC_BAD_SIZE);
    assert(nc_negotiate_v1(NULL, sizeof(base)) == NC_BAD_POINTER);

    NcRequest request = base;
    request.major++;
    transport(nc_fixture_abs_v1(&request, sizeof(request), NULL, NULL), NC_BAD_VERSION);
    request = base;
    request.minimum_minor++;
    transport(nc_fixture_abs_v1(&request, sizeof(request), NULL, NULL), NC_BAD_VERSION);
    request = base;
    request.byte_order = 2;
    transport(nc_fixture_abs_v1(&request, sizeof(request), NULL, NULL), NC_BAD_TARGET);
    request = base;
    request.required_features |= UINT64_C(1) << 60;
    transport(nc_fixture_abs_v1(&request, sizeof(request), NULL, NULL), NC_BAD_FEATURES);
    request = base;
    request.required_features = NC_BASE;
    transport(nc_fixture_abs_v1(&request, sizeof(request), NULL, NULL), NC_BAD_FEATURES);
    request = base;
    request.reserved[4] = 1;
    transport(nc_fixture_abs_v1(&request, sizeof(request), NULL, NULL), NC_BAD_FEATURES);

    struct { NcRequest prefix; uint64_t future; } extended = {base, UINT64_MAX};
    extended.prefix.size = sizeof(extended);
    assert(nc_negotiate_v1(&extended, sizeof(extended)) == NC_OK);
    assert(nc_negotiate_v1(&extended, sizeof(extended.prefix)) == NC_BAD_SIZE);
}

static void layout_vectors(void) {
    int64_t data[] = {999, -1, 2, -3, 4, -5, 6};
    const int64_t expected[] = {1, 2, 3, 4, 5, 6};
    const int64_t marker[] = {-9, -9, -9, -9, -9, -9, -9};
    int64_t output[7];
    memcpy(output, marker, sizeof(output));
    NcFixtureArgs args = matrix(data, sizeof(data));
    args.array.offset = 1;
    NcDestination into = {.data = output, .capacity = sizeof(output)};
    success(nc_fixture_abs_v1(&base, sizeof(base), &args, &into), sizeof(expected), 0);
    assert(memcmp(output, expected, sizeof(expected)) == 0);
    assert(output[6] == marker[6] && data[1] == -1);

    memcpy(output, marker, sizeof(output));
    args.array.shape[0] = 3;
    args.array.shape[1] = 2;
    args.array.strides[0] = 1;
    args.array.strides[1] = 3;
    transport(nc_fixture_abs_v1(&base, sizeof(base), &args, &into), NC_BAD_LAYOUT);
    args = matrix(data, sizeof(data));
    args.array.strides[0] = 0;
    transport(nc_fixture_abs_v1(&base, sizeof(base), &args, &into), NC_BAD_LAYOUT);
    args = matrix(data, sizeof(data) - 2 * sizeof(int64_t));
    transport(nc_fixture_abs_v1(&base, sizeof(base), &args, &into), NC_BAD_LAYOUT);
    args = matrix(data, sizeof(data));
    args.array.offset = UINT64_MAX;
    transport(nc_fixture_abs_v1(&base, sizeof(base), &args, &into), NC_BAD_LAYOUT);
    args = matrix(data, sizeof(data));
    args.array.rank = 9;
    transport(nc_fixture_abs_v1(&base, sizeof(base), &args, &into), NC_BAD_LAYOUT);
    args = matrix(data, sizeof(data));
    args.array.strides[7] = 1;
    transport(nc_fixture_abs_v1(&base, sizeof(base), &args, &into), NC_BAD_LAYOUT);
    args = matrix(data, sizeof(data));
    args.array.data = (const uint8_t *)data + 1;
    transport(nc_fixture_abs_v1(&base, sizeof(base), &args, &into), NC_BAD_POINTER);

    args = matrix(data, sizeof(data));
    into.capacity = sizeof(expected) - 1;
    transport(nc_fixture_abs_v1(&base, sizeof(base), &args, &into), NC_SHORT_BUFFER);
    into.capacity = sizeof(output);
    into.data = data;
    transport(nc_fixture_abs_v1(&base, sizeof(base), &args, &into), NC_OVERLAP);
    assert(data[0] == 999 && data[1] == -1);
    into.data = output;
    args.label.data = (const uint8_t *)output;
    transport(nc_fixture_abs_v1(&base, sizeof(base), &args, &into), NC_OVERLAP);

    const uint8_t invalid_utf8[] = {0xc3, 0x20};
    args.label.data = invalid_utf8;
    args.label.len = sizeof(invalid_utf8);
    transport(nc_fixture_abs_v1(&base, sizeof(base), &args, &into), NC_BAD_VALUE);
    args.label.kind = NC_BYTES;
    args.probe = (NcScalar){.bits = 2, .kind = NC_BOOL};
    transport(nc_fixture_abs_v1(&base, sizeof(base), &args, &into), NC_BAD_VALUE);
    args.probe = (NcScalar){.bits = UINT64_C(1) << 32, .kind = NC_F32};
    transport(nc_fixture_abs_v1(&base, sizeof(base), &args, &into), NC_BAD_VALUE);
    args.probe = (NcScalar){.bits = UINT64_C(0x7ff0000000000000), .kind = NC_F64};
    transport(nc_fixture_abs_v1(&base, sizeof(base), &args, &into), NC_BAD_VALUE);
    assert(memcmp(output, marker, sizeof(output)) == 0);
    args.probe = (NcScalar){.bits = 1, .kind = NC_BOOL};
    success(nc_fixture_abs_v1(&base, sizeof(base), &args, &into), sizeof(expected), 0);

    args.array = (NcArray){.data = data, .bytes = sizeof(data), .offset = 1, .kind = NC_I64};
    success(nc_fixture_abs_v1(&base, sizeof(base), &args, &into), sizeof(int64_t), 0);
    assert(output[0] == 1); /* rank zero is one element */

    const NcDestination empty = {0};
    args.array = (NcArray){.kind = NC_I64, .rank = 2, .shape = {2, 0}, .strides = {0, 1}};
    success(nc_fixture_abs_v1(&base, sizeof(base), &args, &empty), 0, 0);
    args.array.data = data;
    args.array.bytes = sizeof(data);
    args.array.offset = sizeof(data) / sizeof(data[0]);
    success(nc_fixture_abs_v1(&base, sizeof(base), &args, &empty), 0, 0);
    args.array.offset++;
    transport(nc_fixture_abs_v1(&base, sizeof(base), &args, &empty), NC_BAD_LAYOUT);
    args.array.shape[0] = UINT64_MAX;
    args.array.offset--;
    transport(nc_fixture_abs_v1(&base, sizeof(base), &args, &empty), NC_BAD_LAYOUT);
}

static void ownership_and_cleanup(void) {
    int64_t data[] = {-1, 2, -3, 4, -5, 6};
    NcFixtureArgs args = matrix(data, sizeof(data));
    transport(nc_fixture_abs_v1(&base, sizeof(base), &args, &owned), NC_BAD_FEATURES);
    NcReply result = nc_fixture_abs_v1(&with_owned, sizeof(with_owned), &args, &owned);
    success(result, sizeof(data), 1);
    assert(nc_fixture_active_stages() == 0);
    data[0] = INT64_MIN;
    int64_t output[6] = {99, 99, 99, 99, 99, 99};
    assert(nc_blob_copy_v1(result.result_owner, output, sizeof(output) - 1) == NC_SHORT_BUFFER);
    assert(output[0] == 99 && output[5] == 99);
    assert(nc_blob_copy_v1(result.result_owner, output, sizeof(output)) == NC_OK);
    const int64_t expected[] = {1, 2, 3, 4, 5, 6};
    assert(memcmp(output, expected, sizeof(output)) == 0);
    assert(nc_blob_release_v1(result.result_owner) == NC_OK);
    assert(nc_blob_release_v1(result.result_owner) == NC_BAD_HANDLE);
    assert(nc_blob_copy_v1(result.result_owner, output, sizeof(output)) == NC_BAD_HANDLE);

    args.array = (NcArray){.kind = NC_I64, .rank = 1, .shape = {0}, .strides = {1}};
    NcReply empty = nc_fixture_abs_v1(&with_owned, sizeof(with_owned), &args, &owned);
    success(empty, 0, 1);
    assert(empty.result_owner != result.result_owner);
    assert(nc_blob_copy_v1(empty.result_owner, NULL, 0) == NC_OK);
    assert(nc_blob_release_v1(empty.result_owner) == NC_OK);

    data[0] = -1;
    data[1] = INT64_MIN;
    args = matrix(data, sizeof(data));
    const NcDestination into = {.data = output, .capacity = sizeof(output)};
    nc_fixture_refuse_next_stage();
    NcReply refused = nc_fixture_abs_v1(&base, sizeof(base), &args, &into);
    assert(refused.code == NC_CHECKED && refused.detail == 0);
    assert(refused.result_len == 0 && refused.result_owner == 0);
    const char allocation_failure[] =
        "{\"class\":\"host_abort\",\"operation\":\"allocation\","
        "\"message\":\"host allocator refused output staging\"}";
    char allocation_record[sizeof(allocation_failure) - 1];
    assert(refused.diagnostic_len == sizeof(allocation_record));
    assert(nc_blob_copy_v1(refused.diagnostic_owner, allocation_record, sizeof(allocation_record))
           == NC_OK);
    assert(memcmp(allocation_record, allocation_failure, sizeof(allocation_record)) == 0);
    assert(nc_blob_release_v1(refused.diagnostic_owner) == NC_OK);
    assert(nc_fixture_active_stages() == 0);
    assert(memcmp(output, expected, sizeof(output)) == 0);

    NcReply failure = nc_fixture_abs_v1(&base, sizeof(base), &args, &into);
    assert(failure.code == NC_CHECKED && failure.detail == 0);
    assert(failure.result_len == 0 && failure.result_owner == 0);
    assert(failure.diagnostic_owner != 0 && failure.diagnostic_len > 0);
    assert(memcmp(output, expected, sizeof(output)) == 0);
    assert(nc_fixture_active_stages() == 0);
    assert(nc_fixture_initialized_before_failure() == 1);

    data[1] = 2;
    data[4] = INT64_MIN;
    NcReply other = nc_fixture_abs_v1(&with_owned, sizeof(with_owned), &args, &owned);
    assert(other.code == NC_CHECKED && other.result_len == 0 && other.result_owner == 0);
    assert(other.diagnostic_owner != 0 && other.diagnostic_owner != failure.diagnostic_owner);
    assert(nc_fixture_active_stages() == 0);
    assert(nc_fixture_initialized_before_failure() == 4);

    char diagnostic[512];
    memset(diagnostic, '#', sizeof(diagnostic));
    assert(failure.diagnostic_len < sizeof(diagnostic));
    assert(nc_blob_copy_v1(failure.diagnostic_owner, diagnostic, failure.diagnostic_len - 1)
           == NC_SHORT_BUFFER);
    assert(diagnostic[0] == '#');
    assert(nc_blob_copy_v1(failure.diagnostic_owner, diagnostic, sizeof(diagnostic)) == NC_OK);
    assert(diagnostic[failure.diagnostic_len] == '#');
    assert(fwrite(diagnostic, 1, failure.diagnostic_len, stdout) == failure.diagnostic_len);
    assert(putchar('\n') != EOF);
    assert(nc_blob_release_v1(failure.diagnostic_owner) == NC_OK);
    assert(nc_blob_release_v1(failure.diagnostic_owner) == NC_BAD_HANDLE);
    assert(nc_blob_release_v1(other.diagnostic_owner) == NC_OK);
}

int main(void) {
    negotiation();
    layout_vectors();
    ownership_and_cleanup();
    return 0;
}
