/* CPU ABI v1 runtime subset: negotiation and metadata-only dense admission.
 * These private copies of the ratified record layouts deliberately do not
 * define or modify the shared ABI header. The independent consumer checks
 * them against the published layout. Trusted callers provide valid storage.
 */
#include <stdint.h>
#include <stddef.h>
#include <limits.h>

typedef struct {
    uint32_t size;
    uint16_t major, minimum_minor;
    uint8_t byte_order, pointer_bits, size_bits, reserved[5];
    uint64_t required_features;
} Request;

typedef struct {
    const void *data;
    uint64_t bytes, offset;
    uint32_t kind, rank;
    uint64_t shape[8], strides[8];
} Array;

_Static_assert(sizeof(void *) == 8 && sizeof(size_t) == 8, "64-bit target");
_Static_assert(sizeof(Request) == 24 && offsetof(Request, required_features) == 16, "request layout");
_Static_assert(sizeof(Array) == 160 && offsetof(Array, shape) == 32 &&
               offsetof(Array, strides) == 96, "array layout");

enum { BAD_SIZE=1, BAD_VERSION=2, BAD_TARGET=3, BAD_FEATURES=4,
       BAD_POINTER=5, BAD_LAYOUT=6, OVERLAP=8 };
#define BASE UINT64_C(1)
#define ARRAY UINT64_C(2)
#define LIMIT UINT64_C(16777216)

static uint32_t region(const void *p, uint64_t bytes, uint64_t align,
                       uintptr_t *start, uintptr_t *end) {
    if (!bytes) { *start = *end = 0; return 0; }
    if (bytes > INT64_MAX) return BAD_SIZE;
    uintptr_t a = (uintptr_t)p;
    if (!a || a % align) return BAD_POINTER;
    if (bytes > UINTPTR_MAX - a) return BAD_SIZE;
    *start = a;
    *end = a + bytes;
    return 0;
}

static int overlap(uintptr_t a, uintptr_t b, uintptr_t c, uintptr_t d) {
    return a != b && c != d && a < d && c < b;
}

uint32_t nc_negotiate_v1(const void *raw, uint64_t accessible) {
    uintptr_t start, end;
    if (accessible < sizeof(Request)) return BAD_SIZE;
    uint32_t err = region(raw, accessible, 8, &start, &end);
    if (err) return err;
    const Request *r = (const Request *)raw;
    if (r->size < sizeof(Request) || r->size > accessible) return BAD_SIZE;
    if (r->major != 1 || r->minimum_minor > 0) return BAD_VERSION;
    if (r->byte_order != 1 || r->pointer_bits != 64 || r->size_bits != 64) return BAD_TARGET;
    for (size_t i=0; i<5; ++i) if (r->reserved[i]) return BAD_FEATURES;
    if (!(r->required_features & BASE) || (r->required_features & ~(BASE | ARRAY)))
        return BAD_FEATURES;
    return 0;
}

/* Returns ABI detail, zero on success. Writes *count only after all checks.
 * expected_kind is one of NC_I64/NC_F32/NC_F64/NC_BOOL. This helper validates
 * metadata and disjoint output, not pointer provenance or element values.
 */
uint32_t nc_validate_dense_v1(const void *request, uint64_t accessible,
                              const void *raw_array, uint32_t expected_kind,
                              uint64_t *count_out) {
    uint32_t err = nc_negotiate_v1(request, accessible);
    if (err) return err;
    if (!(((const Request *)request)->required_features & ARRAY)) return BAD_FEATURES;
    uintptr_t am, ae, om, oe, bm, be, rm, re;
    if ((err = region(raw_array, sizeof(Array), 8, &am, &ae))) return err;
    if ((err = region(count_out, sizeof(uint64_t), 8, &om, &oe))) return err;
    if ((err = region(request, accessible, 8, &rm, &re))) return err;
    const Array *a = (const Array *)raw_array;
    uint64_t width;
    switch (expected_kind) {
        case 1: case 3: width=8; break;
        case 2: width=4; break;
        case 4: width=1; break;
        default: return BAD_LAYOUT;
    }
    if (a->kind != expected_kind || a->rank > 8 || a->bytes % width) return BAD_LAYOUT;
    for (uint32_t i=a->rank; i<8; ++i)
        if (a->shape[i] || a->strides[i]) return BAD_LAYOUT;
    uint64_t nonzero = 1;
    for (uint32_t i=0; i<a->rank; ++i) {
        uint64_t n = a->shape[i] ? a->shape[i] : 1;
        if (n > LIMIT / nonzero) return BAD_LAYOUT;
        nonzero *= n;
    }
    uint64_t count = 1;
    for (uint32_t i=a->rank; i>0; --i) {
        uint64_t n = a->shape[i-1];
        if (a->strides[i-1] != count) return BAD_LAYOUT;
        if (n && count > UINT64_MAX / n) return BAD_LAYOUT;
        count *= n;
    }
    if (a->offset > UINT64_MAX - count || a->offset + count > a->bytes / width)
        return BAD_LAYOUT;
    if ((err = region(a->data, a->bytes, width, &bm, &be))) return err;
    if (overlap(om, oe, rm, re) || overlap(om, oe, am, ae) || overlap(om, oe, bm, be))
        return OVERLAP;
    *count_out = count;
    return 0;
}
