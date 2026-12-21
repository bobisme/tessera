/* Independent consumer of the ratified v1 record layouts. */
#include <assert.h>
#include <stdint.h>
#include <stddef.h>
#include <stdio.h>
#include "native_call_v1.h"

typedef NcRequest Request;
typedef NcArray Array;
_Static_assert(sizeof(Request) == 24 && offsetof(Request, required_features) == 16, "request");
_Static_assert(sizeof(Array) == 160 && offsetof(Array, strides) == 96, "array");
extern uint32_t nc_validate_dense_v1(const void *, uint64_t, const void *, uint32_t, uint64_t *);

int main(void) {
    Request request = {24,1,0,1,64,64,{0},3};
    int64_t data[7] = {1,2,3,4,5,6,7};
    Array a = {data, 48, 0, 1, 2, {2,3}, {3,1}};
    uint64_t count = 99;
    assert(nc_negotiate_v1(&request, sizeof request) == 0);
    assert(nc_validate_dense_v1(&request, sizeof request, &a, 1, &count) == 0 && count == 6);
    a.offset = 1;
    assert(nc_validate_dense_v1(&request, sizeof request, &a, 1, &count) == 6);
    a.bytes = sizeof data;
    assert(nc_validate_dense_v1(&request, sizeof request, &a, 1, &count) == 0 && count == 6);
    a.strides[0] = 1; a.strides[1] = 3; count = 99;
    assert(nc_validate_dense_v1(&request, sizeof request, &a, 1, &count) == 6 && count == 99);
    a = (Array){NULL,0,0,1,2,{2,0},{0,1}};
    assert(nc_validate_dense_v1(&request, sizeof request, &a, 1, &count) == 0 && count == 0);
    a = (Array){data,8,0,1,0,{0},{0}};
    assert(nc_validate_dense_v1(&request, sizeof request, &a, 1, &count) == 0 && count == 1);
    assert(nc_validate_dense_v1(&request, sizeof request, &a, 1, (uint64_t *)data) == 8);
    assert(nc_validate_dense_v1(&request, sizeof request, &a, 1, &a.shape[0]) == 8);
    assert(nc_validate_dense_v1(&request, sizeof request, &a, 1, &request.required_features) == 8);
    uint8_t bools[3] = {0, 1, 0};
    a = (Array){bools,3,0,4,1,{3},{1}};
    assert(nc_validate_dense_v1(&request, sizeof request, &a, 4, &count) == 0 && count == 3);
    a.kind = 2;
    assert(nc_validate_dense_v1(&request, sizeof request, &a, 4, &count) == 6);
    a = (Array){NULL,0,0,1,2,{16777217,0},{0,1}};
    assert(nc_validate_dense_v1(&request, sizeof request, &a, 1, &count) == 6);
    a = (Array){(uint8_t *)data + 1,8,0,1,1,{1},{1}};
    assert(nc_validate_dense_v1(&request, sizeof request, &a, 1, &count) == 5);
    a = (Array){data,8,0,1,1,{1},{1}};
    a.shape[7] = 1;
    assert(nc_validate_dense_v1(&request, sizeof request, &a, 1, &count) == 6);
    request.minimum_minor = 1;
    assert(nc_negotiate_v1(&request, sizeof request) == 2);
    /* No argument record may be touched before negotiation succeeds. */
    assert(nc_validate_dense_v1(&request, sizeof request, (void *)1, 1, &count) == 2);
    request.minimum_minor = 0; request.required_features = 5;
    assert(nc_negotiate_v1(&request, sizeof request) == 4);
    request.required_features = 3;
    assert(nc_negotiate_v1(&request, 23) == 1);
    request.reserved[0] = 1;
    assert(nc_negotiate_v1(&request, sizeof request) == 4);
    puts("native CPU runtime v1 ok");
    return 0;
}
