/*
 * paw_atomic.h - Swift bridging header for the phone-as-webcam macOS front-end.
 *
 * Inline helpers around Clang's __atomic builtins for the handful of 32-bit
 * header words shared with the Rust host process (see
 * crates/sinks/src/shm.rs). Swift cannot call __atomic_* directly and must not
 * touch the triple-buffer state word with plain loads/stores, so all shared
 * header access goes through these helpers.
 */
#ifndef PAW_ATOMIC_H
#define PAW_ATOMIC_H

#include <fcntl.h>
#include <stddef.h>
#include <stdint.h>
#include <sys/mman.h>

#include "paw_nv12.h"

/* Load a shared 32-bit header word with acquire ordering. */
static inline uint32_t paw_atomic_load_u32(const uint32_t *ptr) {
    return __atomic_load_n(ptr, __ATOMIC_ACQUIRE);
}

/* Load a shared 32-bit header word with relaxed ordering (geometry fields
 * written before the magic word is published with release ordering). */
static inline uint32_t paw_atomic_load_u32_relaxed(const uint32_t *ptr) {
    return __atomic_load_n(ptr, __ATOMIC_RELAXED);
}

/* Seq-cst compare-exchange of a shared 32-bit header word.
 * Returns 1 when the exchange happened, 0 otherwise. Like the C11 builtin,
 * *expected is updated with the observed value when the exchange fails. */
static inline int paw_atomic_cas_u32(uint32_t *ptr, uint32_t *expected, uint32_t desired) {
    return __atomic_compare_exchange_n(ptr, expected, desired, 0, __ATOMIC_SEQ_CST, __ATOMIC_SEQ_CST)
               ? 1
               : 0;
}

static inline int paw_shm_open(const char *name) {
    return shm_open(name, O_RDWR, 0);
}

#endif /* PAW_ATOMIC_H */
