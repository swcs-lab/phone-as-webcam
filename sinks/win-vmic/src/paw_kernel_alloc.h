// paw_kernel_alloc.h - minimal kernel pool allocation helpers for the
// non-trivial C++ objects (PawPcmSource, PawWaveRtMiniport, PawWaveRtStream).
//
// Avoids CUnknown and WDK/sample-specific operator new/delete. Uses
// ExAllocatePool2 (bound pool, non-paged; Windows 10 2004 / build 19041+ only)
// plus placement-new and an explicit destructor call. Compiled cleanly with
// the WDK 10.0.26100.0 kernel C++ settings; the __try/__except guard in
// paw_pcm_source.cpp is MSVC SEH and does not require /EHa on x64.
#pragma once

#include <ntddk.h>

void* __cdecl operator new(decltype(sizeof(0)), void* where) noexcept;
void __cdecl operator delete(void*, void*) noexcept;
// MSVC emits a scalar deleting destructor for polymorphic classes even though
// PawDeleteObject calls the destructor + ExFreePoolWithTag explicitly; satisfy
// the sized deallocation reference without linking a C++ runtime.
void __cdecl operator delete(void*, decltype(sizeof(0))) noexcept;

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
