#include "tessera_abi.h"
#include <assert.h>

/* Freeze the v1 layout in addition to comparing against the generated layout. */
_Static_assert(sizeof(TesseraAbiDescriptor) == 24, "v1 descriptor");
_Static_assert(sizeof(TesseraAbiScalar) == 16, "v1 scalar");
_Static_assert(sizeof(TesseraAbiDiagnostic) == 200, "v1 diagnostic");
_Static_assert(sizeof(TesseraAbiOrigin) == 224, "v1 origin");
_Static_assert(sizeof(TesseraAbiStatus) == 856, "v1 status");
_Static_assert(offsetof(TesseraAbiStatus, call) == 632, "v1 call origin");

static const TesseraAbiDescriptor request = TESSERA_ABI_DESCRIPTOR_INIT(TESSERA_FEATURES);

static void negotiation(void)
{
    TesseraAbiDescriptor bad = request;
    assert(tessera_abi_negotiate(&request, sizeof(request)) == TESSERA_ABI_OK);
    assert(tessera_abi_negotiate(&request, sizeof(request) - 1) == TESSERA_BAD_SIZE);
    assert(tessera_abi_negotiate(NULL, sizeof(request)) == TESSERA_BAD_POINTER);
    bad.major++;
    assert(tessera_abi_negotiate(&bad, sizeof(bad)) == TESSERA_BAD_VERSION);
    /* A bad descriptor must be rejected before consuming other data. */
    assert(tessera_abi_validate_utf8(&bad, sizeof(bad), NULL, 1) == TESSERA_BAD_VERSION);
    bad = request;
    bad.descriptor_size--;
    assert(tessera_abi_negotiate(&bad, sizeof(bad)) == TESSERA_BAD_SIZE);
    bad = request;
    bad.descriptor_size++;
    assert(tessera_abi_negotiate(&bad, sizeof(bad)) == TESSERA_BAD_SIZE);
    bad = request;
    bad.byte_order++;
    assert(tessera_abi_negotiate(&bad, sizeof(bad)) == TESSERA_BAD_TARGET);
    bad = request;
    bad.pointer_bits = 32;
    assert(tessera_abi_negotiate(&bad, sizeof(bad)) == TESSERA_BAD_TARGET);
    bad = request;
    bad.size_bits = 32;
    assert(tessera_abi_negotiate(&bad, sizeof(bad)) == TESSERA_BAD_TARGET);
    bad = request;
    bad.reserved[4] = 1;
    assert(tessera_abi_negotiate(&bad, sizeof(bad)) == TESSERA_BAD_FEATURES);
    bad = request;
    bad.required_features = 0;
    assert(tessera_abi_negotiate(&bad, sizeof(bad)) == TESSERA_ABI_OK);
    assert(tessera_abi_validate_utf8(&bad, sizeof(bad), NULL, 0) == TESSERA_BAD_FEATURES);

    struct { TesseraAbiDescriptor prefix; uint64_t extension; } future = { request, 42 };
    future.prefix.descriptor_size = sizeof(future);
    assert(tessera_abi_negotiate(&future, sizeof(future)) == TESSERA_ABI_OK);
    future.prefix.required_features |= UINT64_C(1) << 63;
    assert(tessera_abi_negotiate(&future, sizeof(future)) == TESSERA_BAD_FEATURES);
}

static uint32_t scalar(uint32_t kind, uint64_t bits, uint32_t policy)
{
    const TesseraAbiScalar value = { kind, 0, bits };
    return tessera_abi_validate_scalar(&request, sizeof(request), value, kind, policy);
}

static void scalars(void)
{
    assert(scalar(TESSERA_KIND_I8, (uint64_t)INT8_MIN, TESSERA_POLICY_NONE) == TESSERA_ABI_OK);
    assert(scalar(TESSERA_KIND_I8, 128, TESSERA_POLICY_NONE) == TESSERA_BAD_RANGE);
    assert(scalar(TESSERA_KIND_I16, (uint64_t)INT16_MIN, TESSERA_POLICY_NONE) == TESSERA_ABI_OK);
    assert(scalar(TESSERA_KIND_I16, (uint64_t)INT16_MIN - 1, TESSERA_POLICY_NONE) == TESSERA_BAD_RANGE);
    assert(scalar(TESSERA_KIND_I32, INT32_MAX, TESSERA_POLICY_NONE) == TESSERA_ABI_OK);
    assert(scalar(TESSERA_KIND_I32, (uint64_t)INT32_MAX + 1, TESSERA_POLICY_NONE) == TESSERA_BAD_RANGE);
    assert(scalar(TESSERA_KIND_I64, (uint64_t)INT64_MIN, TESSERA_POLICY_NONE) == TESSERA_ABI_OK);
    assert(scalar(TESSERA_KIND_U8, UINT8_MAX, TESSERA_POLICY_NONE) == TESSERA_ABI_OK);
    assert(scalar(TESSERA_KIND_U8, UINT8_MAX + 1, TESSERA_POLICY_NONE) == TESSERA_BAD_RANGE);
    assert(scalar(TESSERA_KIND_U16, UINT16_MAX, TESSERA_POLICY_NONE) == TESSERA_ABI_OK);
    assert(scalar(TESSERA_KIND_U16, UINT16_MAX + 1, TESSERA_POLICY_NONE) == TESSERA_BAD_RANGE);
    assert(scalar(TESSERA_KIND_U32, UINT32_MAX, TESSERA_POLICY_NONE) == TESSERA_ABI_OK);
    assert(scalar(TESSERA_KIND_U32, (uint64_t)UINT32_MAX + 1, TESSERA_POLICY_NONE) == TESSERA_BAD_RANGE);
    assert(scalar(TESSERA_KIND_U64, UINT64_MAX, TESSERA_POLICY_NONE) == TESSERA_ABI_OK);
    assert(scalar(TESSERA_KIND_BOOL, 0, TESSERA_POLICY_NONE) == TESSERA_ABI_OK);
    assert(scalar(TESSERA_KIND_BOOL, 1, TESSERA_POLICY_NONE) == TESSERA_ABI_OK);
    assert(scalar(TESSERA_KIND_BOOL, 2, TESSERA_POLICY_NONE) == TESSERA_BAD_RANGE);
    assert(scalar(255, 0, TESSERA_POLICY_NONE) == TESSERA_BAD_KIND);
    assert(scalar(TESSERA_KIND_I32, 0, TESSERA_POLICY_FINITE) == TESSERA_BAD_POLICY);
    TesseraAbiScalar value = { TESSERA_KIND_I32, 0, 0 };
    assert(tessera_abi_validate_scalar(&request, sizeof(request), value, TESSERA_KIND_U32,
                                      TESSERA_POLICY_NONE) == TESSERA_BAD_KIND);
    value.reserved = 1;
    assert(tessera_abi_validate_scalar(&request, sizeof(request), value, TESSERA_KIND_I32,
                                      TESSERA_POLICY_NONE) == TESSERA_BAD_RANGE);

    assert(scalar(TESSERA_KIND_F32, 0x80000000, TESSERA_POLICY_FINITE) == TESSERA_ABI_OK);
    assert(scalar(TESSERA_KIND_F32, 0x7f800000, TESSERA_POLICY_FINITE) == TESSERA_NONFINITE);
    assert(scalar(TESSERA_KIND_F32, 0x7fc00000, TESSERA_POLICY_IEEE) == TESSERA_ABI_OK);
    assert(scalar(TESSERA_KIND_F32, UINT64_C(1) << 32, TESSERA_POLICY_IEEE) == TESSERA_BAD_RANGE);
    assert(scalar(TESSERA_KIND_F64, 1, TESSERA_POLICY_FINITE) == TESSERA_ABI_OK);
    assert(scalar(TESSERA_KIND_F64, UINT64_C(0x7ff8000000000000), TESSERA_POLICY_FINITE)
           == TESSERA_NONFINITE);
    assert(scalar(TESSERA_KIND_F64, UINT64_C(0xfff0000000000000), TESSERA_POLICY_IEEE)
           == TESSERA_ABI_OK);
    assert(scalar(TESSERA_KIND_F64, 0, TESSERA_POLICY_NONE) == TESSERA_BAD_POLICY);
}

static void utf8(void)
{
    const uint8_t text[] = { 0, 0xe2, 0x98, 0x83 };
    const uint8_t overlong[] = { 0xc0, 0x80 };
    assert(tessera_abi_validate_utf8(&request, sizeof(request), text, sizeof(text)) == TESSERA_ABI_OK);
    assert(tessera_abi_validate_utf8(&request, sizeof(request), text, sizeof(text) - 1) == TESSERA_BAD_UTF8);
    assert(tessera_abi_validate_utf8(&request, sizeof(request), overlong, sizeof(overlong)) == TESSERA_BAD_UTF8);
    assert(tessera_abi_validate_utf8(&request, sizeof(request), NULL, 0) == TESSERA_ABI_OK);
    assert(tessera_abi_validate_utf8(&request, sizeof(request), NULL, 1) == TESSERA_BAD_POINTER);
    assert(tessera_abi_validate_utf8(&request, sizeof(request), text, SIZE_MAX) == TESSERA_BAD_SIZE);
}

static void statuses(void)
{
    TesseraAbiStatus status = { 0 };
    assert(tessera_abi_validate_status(&request, sizeof(request), &status) == TESSERA_ABI_OK);
    assert(tessera_abi_validate_status(&request, sizeof(request), NULL) == TESSERA_BAD_POINTER);
    status.code = TESSERA_FAILURE_ARITHMETIC;
    assert(tessera_abi_validate_status(&request, sizeof(request), &status) == TESSERA_BAD_STATUS);
    status.tag = TESSERA_STATUS_CHECKED_FAILURE;
    status.operation = (TesseraAbiDiagnostic){ .len = 3, .bytes = "div" };
    status.declaration = (TesseraAbiOrigin){ .line = 7, .start = 1, .end = 8,
        .file = { .len = 5, .bytes = "d.tes" } };
    status.call = (TesseraAbiOrigin){ .line = 22, .start = 3, .end = 9 };
    assert(tessera_abi_validate_status(&request, sizeof(request), &status) == TESSERA_ABI_OK);
    status.call.line = 0;
    assert(tessera_abi_validate_status(&request, sizeof(request), &status) == TESSERA_BAD_STATUS);
    status.call.line = 22;
    status.call.end = 2;
    assert(tessera_abi_validate_status(&request, sizeof(request), &status) == TESSERA_BAD_STATUS);
    status.call.end = 9;
    status.declaration.file.len = TESSERA_DIAGNOSTIC_BYTES + 1;
    assert(tessera_abi_validate_status(&request, sizeof(request), &status) == TESSERA_BAD_STATUS);
    status.declaration.file.len = 5;
    status.declaration.file.bytes[3] = 0xff;
    assert(tessera_abi_validate_status(&request, sizeof(request), &status) == TESSERA_BAD_STATUS);
    status = (TesseraAbiStatus){ .tag = TESSERA_STATUS_ERR, .code = 99 };
    assert(tessera_abi_validate_status(&request, sizeof(request), &status) == TESSERA_ABI_OK);
    status.tag = TESSERA_STATUS_CHECKED_FAILURE;
    assert(tessera_abi_validate_status(&request, sizeof(request), &status) == TESSERA_BAD_STATUS);
    status.tag = TESSERA_STATUS_ABI_ERROR;
    status.code = TESSERA_BAD_UTF8;
    assert(tessera_abi_validate_status(&request, sizeof(request), &status) == TESSERA_ABI_OK);
    status.tag = 99;
    assert(tessera_abi_validate_status(&request, sizeof(request), &status) == TESSERA_BAD_STATUS);
}

int main(void)
{
    negotiation();
    scalars();
    utf8();
    statuses();
    return 0;
}
