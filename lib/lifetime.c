// Checked Deox references are opaque 64-bit handles. Raw userspace pointers
// (literals, C inputs) never have bit 63 set on the supported x86-64 host.
// Slots can be reused immediately. An old handle never names a new borrow.
#include <stdint.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>

typedef struct {
    uintptr_t address;
    size_t bytes;
    const char *site;
    uint32_t generation;
    unsigned kind;
} Loan;

typedef struct {
    uint64_t handle;
    const char *site;
    unsigned reason;
} Expired;

static Loan *loans;
static size_t count, capacity;
static Expired history[256];
static unsigned cursor;

static uint64_t handle(size_t i) {
    return (UINT64_C(1) << 63) | ((uint64_t)loans[i].generation << 32) | i;
}

static int overlaps(uintptr_t a, size_t n, uintptr_t b, size_t m) {
    return n && m && (a <= b ? b - a < n : a - b < m);
}

static void retire(size_t i, unsigned reason) {
    history[cursor++ % 256] = (Expired){handle(i), loans[i].site, reason};
    loans[i].site = NULL;
    loans[i].address = 0;
    if (++loans[i].generation == (1u << 31))
        abort();
}

static void expire_locked(void *ptr, size_t bytes, unsigned reason) {
    if (!ptr || !bytes)
        return;
    for (size_t i = 0; i < count; ++i) {
        Loan *l = &loans[i];
        // Ending a local in a suspended frame does not end the enclosing
        // task. Removing a buffer element invalidates any overlapping slice.
        uintptr_t start = (uintptr_t)ptr;
        int contained =
            l->address >= start && l->bytes <= bytes && l->address - start <= bytes - l->bytes;
        if (l->site &&
            (contained || (reason == 4 && overlaps(start, bytes, l->address, l->bytes))))
            retire(i, reason);
    }
}

static void *borrow_locked(void *ptr, size_t bytes, const char *site, unsigned kind) {
    if (!ptr || !bytes)
        return ptr;
    uintptr_t addr = (uintptr_t)ptr;
    size_t slot = count;
    for (size_t i = 0; i < count; ++i) {
        Loan *l = &loans[i];
#ifdef DX_BORROW
        // Only independent root borrows participate. Reborrowing through a
        // reference must not revoke its parent.
        if (kind && l->site && l->kind && (kind == 2 || l->kind == 2) &&
            overlaps(addr, bytes, l->address, l->bytes))
            retire(i, 5);
#endif
        if (!l->site)
            slot = i;
        else if (l->address == addr && l->bytes == bytes && l->site == site && l->kind == kind)
            return (void *)handle(i);
    }
    if (slot == count) {
        if (count == capacity) {
            capacity = capacity ? capacity * 2 : 64;
            if (capacity > UINT32_MAX)
                abort();
            loans = realloc(loans, capacity * sizeof(*loans));
            if (!loans)
                abort();
        }
        loans[count++].generation = 1;
    }
    loans[slot] = (Loan){addr, bytes, site, loans[slot].generation, kind};
    return (void *)handle(slot);
}

static void *access_locked(void *ptr, const char *use, size_t alignment, size_t length) {
    uint64_t h = (uintptr_t)ptr;
    if (!(h >> 63)) {
        if (length && (!ptr || h % alignment)) {
            fprintf(stderr, "Deox runtime error [R0307] null or misaligned reference at %s\n",
                    use);
            exit(86);
        }
        return ptr;
    }
    size_t i = (uint32_t)h;
    if (i < count && loans[i].site && handle(i) == h)
        return (void *)loans[i].address;
    static const char *reasons[] = {
        "expired generation", "storage lifetime ended", "owner moved",     "buffer reallocated",
        "element removed",    "conflicting borrow",     "allocation freed"};
    Expired e = {h, "unknown (history evicted)", 0};
    for (size_t j = 0; j < 256; ++j)
        if (history[j].handle == h)
            e = history[j];
    fprintf(stderr,
            "Deox runtime error [R030%u] invalid reference: %s\n  borrowed at %s\n  accessed "
            "at %s\n",
            e.reason, reasons[e.reason], e.site, use);
    exit(86);
}

// The instrumentation table is process-wide because owners can move to
// another thread. Never hold this lock while invoking application code.
static atomic_flag registry = ATOMIC_FLAG_INIT;

static void acquire(void) {
    while (atomic_flag_test_and_set_explicit(&registry, memory_order_acquire)) {}
}

void dx_expire(void *ptr, size_t bytes, unsigned reason) {
    acquire();
    expire_locked(ptr, bytes, reason);
    atomic_flag_clear_explicit(&registry, memory_order_release);
}

void *dx_borrow(void *ptr, size_t bytes, const char *site, unsigned kind) {
    acquire();
    void *result = borrow_locked(ptr, bytes, site, kind);
    atomic_flag_clear_explicit(&registry, memory_order_release);
    return result;
}

void *dx_access(void *ptr, const char *use, size_t alignment, size_t length) {
    acquire();
    void *result = access_locked(ptr, use, alignment, length);
    atomic_flag_clear_explicit(&registry, memory_order_release);
    return result;
}
