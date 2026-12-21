#ifndef TESSERA_NATIVE_CALL_V1_H
#define TESSERA_NATIVE_CALL_V1_H

#include <stddef.h>
#include <stdint.h>

/* Native CPU boundary v1. Numeric constants, not C enum fields. */
enum {
    NC_OK = 0, NC_CHECKED = 1, NC_ABI_ERROR = 2, NC_ABORT = 3,
    NC_BAD_SIZE = 1, NC_BAD_VERSION = 2, NC_BAD_TARGET = 3,
    NC_BAD_FEATURES = 4, NC_BAD_POINTER = 5, NC_BAD_LAYOUT = 6,
    NC_BAD_VALUE = 7, NC_OVERLAP = 8, NC_SHORT_BUFFER = 9,
    NC_BAD_HANDLE = 10, NC_INTERNAL = 11,
    NC_INTO = 0, NC_OWNED = 1,
    NC_I64 = 1, NC_F32 = 2, NC_F64 = 3, NC_BOOL = 4,
    NC_UTF8 = 1, NC_BYTES = 2,
    NC_ABI_MAJOR = 1, NC_ABI_MINOR = 0, NC_LITTLE_ENDIAN = 1,
    NC_RANK_MAX = 8
};

#define NC_BASE UINT64_C(1)
#define NC_ARRAY UINT64_C(2)
#define NC_TEXT UINT64_C(4)
#define NC_SCALAR UINT64_C(8)
#define NC_OWNED_RESULT UINT64_C(16)
#define NC_FIXTURE_REQUIRED (NC_BASE | NC_ARRAY | NC_TEXT | NC_SCALAR)

typedef struct {
    uint32_t size;
    uint16_t major;
    uint16_t minimum_minor;
    uint8_t byte_order;
    uint8_t pointer_bits;
    uint8_t size_bits;
    uint8_t reserved[5];
    uint64_t required_features;
} NcRequest;

#define NC_REQUEST(features) \
    {sizeof(NcRequest), NC_ABI_MAJOR, NC_ABI_MINOR, NC_LITTLE_ENDIAN, 64, 64, {0}, (features)}

typedef struct {
    const void *data;
    uint64_t bytes;
    uint64_t offset;
    uint32_t kind;
    uint32_t rank;
    uint64_t shape[NC_RANK_MAX];
    uint64_t strides[NC_RANK_MAX];
} NcArray;

typedef struct {
    const uint8_t *data;
    uint64_t len;
    uint32_t kind;
    uint32_t reserved;
} NcText;

typedef struct {
    uint64_t bits;
    uint32_t kind;
    uint32_t reserved;
} NcScalar;

typedef struct {
    void *data;
    uint64_t capacity;
    uint32_t mode;
    uint32_t reserved;
} NcDestination;

typedef struct {
    uint32_t code;
    uint32_t detail;
    uint64_t result_len;
    uint64_t result_owner;
    uint64_t diagnostic_len;
    uint64_t diagnostic_owner;
} NcReply;

/* Entry-specific arguments; other bindings generate their own fixed layout. */
typedef struct {
    NcArray array;
    NcText label;
    NcScalar probe;
} NcFixtureArgs;

uint32_t nc_negotiate_v1(const void *request, uint64_t accessible);
NcReply nc_fixture_abs_v1(const void *request, uint64_t accessible,
                         const NcFixtureArgs *args, const NcDestination *destination);
/* Blob operations return zero or a transport detail code. */
uint32_t nc_blob_copy_v1(uint64_t owner, void *data, uint64_t capacity);
uint32_t nc_blob_release_v1(uint64_t owner);

/* Fixture observability only; excluded from the proposed runtime interface. */
uint64_t nc_fixture_active_stages(void);
uint64_t nc_fixture_initialized_before_failure(void);
void nc_fixture_refuse_next_stage(void);

_Static_assert(sizeof(void *) == 8 && sizeof(size_t) == 8, "64-bit C target");
_Static_assert(sizeof(NcRequest) == 24 && _Alignof(NcRequest) == 8, "request layout");
_Static_assert(offsetof(NcRequest, required_features) == 16, "features offset");
_Static_assert(sizeof(NcArray) == 160 && _Alignof(NcArray) == 8, "array layout");
_Static_assert(offsetof(NcArray, offset) == 16 && offsetof(NcArray, kind) == 24 &&
               offsetof(NcArray, rank) == 28 && offsetof(NcArray, shape) == 32 &&
               offsetof(NcArray, strides) == 96, "array offsets");
_Static_assert(sizeof(NcText) == 24 && offsetof(NcText, kind) == 16, "text layout");
_Static_assert(sizeof(NcScalar) == 16 && offsetof(NcScalar, kind) == 8, "scalar layout");
_Static_assert(sizeof(NcDestination) == 24 && offsetof(NcDestination, mode) == 16,
               "destination layout");
_Static_assert(sizeof(NcReply) == 40 && _Alignof(NcReply) == 8 &&
               offsetof(NcReply, result_len) == 8 && offsetof(NcReply, result_owner) == 16 &&
               offsetof(NcReply, diagnostic_len) == 24 && offsetof(NcReply, diagnostic_owner) == 32,
               "reply layout");
_Static_assert(sizeof(NcFixtureArgs) == 200 && offsetof(NcFixtureArgs, label) == 160 &&
               offsetof(NcFixtureArgs, probe) == 184, "fixture argument layout");

#endif
