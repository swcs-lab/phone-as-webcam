#ifndef PAW_ATOMIC_H
#define PAW_ATOMIC_H

#include <fcntl.h>
#include <stddef.h>
#include <stdint.h>
#include <sys/mman.h>

/*
 * Inline atomic helpers for the lock-free triple-buffer header shared with the
 * Rust host (crates/sinks/src/shm.rs). Every header field we touch (state at
 * offset 40, slot_seq[0..2] at offsets 48..56) is 4-byte aligned inside the
 * page-aligned mapping, and all accesses go through Clang __atomic builtins so
 * they are never torn or reordered by the optimizer.
 */

static inline uint32_t paw_atomic_load_u32(const void *base, size_t offset) {
    const uint32_t *p = (const uint32_t *)((const uint8_t *)base + offset);
    return __atomic_load_n(p, __ATOMIC_SEQ_CST);
}

static inline uint32_t paw_atomic_load_acquire_u32(const void *base, size_t offset) {
    const uint32_t *p = (const uint32_t *)((const uint8_t *)base + offset);
    return __atomic_load_n(p, __ATOMIC_ACQUIRE);
}

static inline int paw_atomic_cas_u32(void *base, size_t offset, uint32_t expected, uint32_t desired) {
    uint32_t *p = (uint32_t *)((uint8_t *)base + offset);
    return __atomic_compare_exchange_n(p, &expected, desired, 0, __ATOMIC_SEQ_CST, __ATOMIC_SEQ_CST) ? 1 : 0;
}

static inline int paw_shm_open(const char *name) {
    return shm_open(name, O_RDWR, 0);
}

#endif /* PAW_ATOMIC_H */
