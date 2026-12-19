// paw_kernel_alloc.h - minimal kernel pool allocation helpers for the
// non-trivial C++ objects in this scaffold (PawPcmSource, PawWaveRtMiniport,
// PawWaveRtStream).
//
// WDK VERIFICATION REQUIRED: this avoids relying on CUnknown and on any
// WDK/sample-specific overloaded operator new/delete. It uses ExAllocatePool2
// (bound pool, non-paged; Windows 10 2004 / build 19041+ only) plus a
// placement-new helper and an explicit destructor call. Confirm with the
// installed WDK toolchain that declaring the placement operator new below is
// accepted under the kernel C++ settings and that no transitively included
// header (e.g. <new>) already declares it, which would conflict. Placement
// new/delete themselves need no C++ EH runtime; the __try/__except guard in
// paw_pcm_source.cpp is MSVC SEH and does not require /EHa on x64.
// If the WDK provides/requires another pattern (e.g. the audio class operator
// new/delete helper), replace only these two templates and keep the call sites
// unchanged.
#pragma once

#include <ntddk.h>

inline void* __cdecl operator new(decltype(sizeof(0)), void* where) noexcept { return where; }
inline void __cdecl operator delete(void*, void*) noexcept {}

template <typename T, typename... Args>
T* PawNewObject(POOL_FLAGS flags, ULONG tag, Args&&... args) {
    void* memory = ExAllocatePool2(flags, sizeof(T), tag);
    if (memory == nullptr) {
        return nullptr;
    }
    return new (memory) T(static_cast<Args&&>(args)...);
}

template <typename T>
void PawDeleteObject(T* object, ULONG tag) {
    if (object == nullptr) {
        return;
    }
    object->~T();
    ExFreePoolWithTag(object, tag);
}
