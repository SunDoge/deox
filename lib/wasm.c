// Single-threaded wasm32. The heap starts above static data and the stack.
// Free blocks are sorted by address, split on allocation and coalesced on free.
#include <stddef.h>
#include <stdint.h>

typedef struct Block {
    uint32_t size; // includes this header
    struct Block *next;
} Block;
_Static_assert(sizeof(Block) == 8, "expected wasm32");
extern unsigned char __heap_base;
static Block *available;
static uintptr_t top;

void *memcpy(void *dest, const void *src, size_t n) {
    unsigned char *d = dest;
    const unsigned char *s = src;
    for (size_t i = 0; i < n; ++i) d[i] = s[i];
    return dest;
}
void *memmove(void *dest, const void *src, size_t n) {
    if ((uintptr_t)dest <= (uintptr_t)src) return memcpy(dest, src, n);
    unsigned char *d = dest;
    const unsigned char *s = src;
    while (n) { --n; d[n] = s[n]; }
    return dest;
}
void *memset(void *dest, int value, size_t n) {
    unsigned char *d = dest;
    for (size_t i = 0; i < n; ++i) d[i] = (unsigned char)value;
    return dest;
}

static void merge(Block *b) {
    if (b && b->next && (uintptr_t)b + b->size == (uintptr_t)b->next) {
        b->size += b->next->size;
        b->next = b->next->next;
    }
}

void free(void *ptr) {
    if (!ptr) return;
    Block *b = (Block *)ptr - 1, *prev = NULL;
    Block **slot = &available;
    while (*slot && (uintptr_t)*slot < (uintptr_t)b) {
        prev = *slot;
        slot = &prev->next;
    }
    b->next = *slot;
    *slot = b;
    merge(b);
    merge(prev);
}

void *malloc(size_t n) {
    if (n > INT32_MAX) return NULL;
    uint32_t size = ((n ? n : 1) + sizeof(Block) + 7) & ~7u;
    Block **slot = &available;
    while (*slot && (*slot)->size < size) slot = &(*slot)->next;
    Block *b = *slot;
    if (b) {
        *slot = b->next;
        if (b->size - size >= 16) {
            Block *rest = (Block *)((uintptr_t)b + size);
            rest->size = b->size - size;
            rest->next = *slot;
            *slot = rest;
            b->size = size;
        }
    } else {
        if (!top) top = ((uintptr_t)&__heap_base + 7) & ~7u;
        if (size > UINT32_MAX - top) return NULL;
        uint32_t end = top + size;
        size_t pages = ((end - 1) >> 16) + 1;
        size_t current = __builtin_wasm_memory_size(0);
        if (pages > current && __builtin_wasm_memory_grow(0, pages-current) == (size_t)-1)
            return NULL;
        b = (Block *)top;
        b->size = size;
        top = end;
    }
    return b + 1;
}

void *calloc(size_t count, size_t stride) {
    if (stride && count > INT32_MAX / stride) return NULL;
    size_t n = count * stride;
    void *p = malloc(n);
    return p ? memset(p, 0, n) : NULL;
}

void *realloc(void *p, size_t n) {
    if (!p) return malloc(n);
    if (!n) { free(p); return NULL; }
    uint32_t old = ((Block *)p)[-1].size - sizeof(Block);
    if (old >= n) return p;
    void *q = malloc(n);
    if (q) { memcpy(q, p, old); free(p); }
    return q;
}

__attribute__((export_name("deox_alloc")))
void *deox_alloc(size_t n) { return malloc(n); }
__attribute__((export_name("deox_free")))
void deox_free(void *p) { free(p); }

// LLVM lowers frem to libm. Web targets have no libc. Reducing by binary
// multiples keeps each subtraction exact, even for subnormals.
double fmod(double x, double y) {
    if (!__builtin_isfinite(x) || __builtin_isnan(y) || y == 0)
        return __builtin_nan("");
    double r = __builtin_fabs(x);
    const double unit = __builtin_fabs(y);
    if (r < unit) return x;
    double d = unit;
    while (d + d <= r) d += d;
    for (;;) {
        if (r >= d) r -= d;
        if (d == unit) return __builtin_copysign(r, x);
        d *= 0.5;
    }
}
float fmodf(float x, float y) { return (float)fmod(x, y); }

// wasm.nearest rounds ties to even. Deox round uses ties away from zero.
double round(double x) {
    double integer = __builtin_trunc(x);
    return __builtin_fabs(x - integer) >= 0.5
        ? integer + __builtin_copysign(1.0, x) : integer;
}
float roundf(float x) { return (float)round(x); }
