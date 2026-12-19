#include "vcam_enum.h"

#include <algorithm>
#include <new>

#include "vcam_caps.h"
#include "vcam_filter.h"

namespace vcam {

// ---------------------------------------------------------------------------
// VcamEnumMediaTypes
// ---------------------------------------------------------------------------

VcamEnumMediaTypes::VcamEnumMediaTypes() {
    // Unlike VcamEnumPins, this enumerator does not hold a filter reference,
    // so count it directly to keep the DLL loaded while it is alive.
    g_cObjects.fetch_add(1, std::memory_order_relaxed);
}

VcamEnumMediaTypes::~VcamEnumMediaTypes() {
    g_cObjects.fetch_sub(1, std::memory_order_acq_rel);
}

HRESULT STDMETHODCALLTYPE VcamEnumMediaTypes::QueryInterface(REFIID riid, void** ppvObject) {
    if (ppvObject == nullptr) {
        return E_POINTER;
    }
    if (riid == __uuidof(IUnknown) || riid == __uuidof(IEnumMediaTypes)) {
        *ppvObject = static_cast<IEnumMediaTypes*>(this);
        AddRef();
        return S_OK;
    }
    *ppvObject = nullptr;
    return E_NOINTERFACE;
}

ULONG STDMETHODCALLTYPE VcamEnumMediaTypes::AddRef() {
    return refCount_.fetch_add(1, std::memory_order_relaxed) + 1;
}

ULONG STDMETHODCALLTYPE VcamEnumMediaTypes::Release() {
    const ULONG remaining = refCount_.fetch_sub(1, std::memory_order_acq_rel) - 1;
    if (remaining == 0) {
        delete this;
    }
    return remaining;
}

HRESULT STDMETHODCALLTYPE VcamEnumMediaTypes::Next(ULONG cMediaTypes, AM_MEDIA_TYPE** apMediaTypes,
                                                   ULONG* pcFetched) {
    if (apMediaTypes == nullptr) {
        return E_POINTER;
    }
    if (cMediaTypes > 1 && pcFetched == nullptr) {
        return E_POINTER;
    }
    if (pcFetched != nullptr) {
        *pcFetched = 0;
    }
    if (cMediaTypes == 0) {
        return S_OK;
    }

    std::lock_guard<std::mutex> lock(mutex_);
    const size_t remaining = kVideoProfileCount - index_;
    const ULONG wanted = std::min<ULONG>(cMediaTypes, static_cast<ULONG>(remaining));
    if (wanted == 0) {
        return S_FALSE;
    }

    // Build all requested types first so a failure leaves the enumerator
    // position and output array untouched.
    AM_MEDIA_TYPE* built[kVideoProfileCount] = {};
    for (ULONG i = 0; i < wanted; ++i) {
        AM_MEDIA_TYPE* mt = static_cast<AM_MEDIA_TYPE*>(CoTaskMemAlloc(sizeof(AM_MEDIA_TYPE)));
        if (mt == nullptr) {
            for (ULONG j = 0; j < i; ++j) {
                FreeMediaTypeFields(built[j]);
                CoTaskMemFree(built[j]);
            }
            return E_OUTOFMEMORY;
        }
        if (!BuildMediaType(kVideoProfiles[index_ + i], mt)) {
            CoTaskMemFree(mt);
            for (ULONG j = 0; j < i; ++j) {
                FreeMediaTypeFields(built[j]);
                CoTaskMemFree(built[j]);
            }
            return E_OUTOFMEMORY;
        }
        built[i] = mt;
    }
    for (ULONG i = 0; i < wanted; ++i) {
        apMediaTypes[i] = built[i];
    }
    index_ += wanted;
    if (pcFetched != nullptr) {
        *pcFetched = wanted;
    }
    return (wanted == cMediaTypes) ? S_OK : S_FALSE;
}

HRESULT STDMETHODCALLTYPE VcamEnumMediaTypes::Skip(ULONG cMediaTypes) {
    std::lock_guard<std::mutex> lock(mutex_);
    const size_t remaining = kVideoProfileCount - index_;
    const size_t skip = std::min<size_t>(cMediaTypes, remaining);
    index_ += skip;
    return (skip == cMediaTypes) ? S_OK : S_FALSE;
}

HRESULT STDMETHODCALLTYPE VcamEnumMediaTypes::Reset() {
    std::lock_guard<std::mutex> lock(mutex_);
    index_ = 0;
    return S_OK;
}

HRESULT STDMETHODCALLTYPE VcamEnumMediaTypes::Clone(IEnumMediaTypes** ppEnum) {
    if (ppEnum == nullptr) {
        return E_POINTER;
    }
    *ppEnum = nullptr;
    auto* clone = new (std::nothrow) VcamEnumMediaTypes();
    if (clone == nullptr) {
        return E_OUTOFMEMORY;
    }
    {
        std::lock_guard<std::mutex> lock(mutex_);
        clone->index_ = index_;
    }
    *ppEnum = static_cast<IEnumMediaTypes*>(clone);
    return S_OK;
}

// ---------------------------------------------------------------------------
// VcamEnumPins
// ---------------------------------------------------------------------------

VcamEnumPins::VcamEnumPins(VcamFilter* filter) : filter_(filter) {
    if (filter_ != nullptr) {
        filter_->AddRef();
    }
}

VcamEnumPins::~VcamEnumPins() {
    if (filter_ != nullptr) {
        filter_->Release();
    }
}

HRESULT STDMETHODCALLTYPE VcamEnumPins::QueryInterface(REFIID riid, void** ppvObject) {
    if (ppvObject == nullptr) {
        return E_POINTER;
    }
    if (riid == __uuidof(IUnknown) || riid == __uuidof(IEnumPins)) {
        *ppvObject = static_cast<IEnumPins*>(this);
        AddRef();
        return S_OK;
    }
    *ppvObject = nullptr;
    return E_NOINTERFACE;
}

ULONG STDMETHODCALLTYPE VcamEnumPins::AddRef() {
    return refCount_.fetch_add(1, std::memory_order_relaxed) + 1;
}

ULONG STDMETHODCALLTYPE VcamEnumPins::Release() {
    const ULONG remaining = refCount_.fetch_sub(1, std::memory_order_acq_rel) - 1;
    if (remaining == 0) {
        delete this;
    }
    return remaining;
}

HRESULT STDMETHODCALLTYPE VcamEnumPins::Next(ULONG cPins, IPin** ppPins, ULONG* pcFetched) {
    if (ppPins == nullptr) {
        return E_POINTER;
    }
    if (cPins > 1 && pcFetched == nullptr) {
        return E_POINTER;
    }
    if (pcFetched != nullptr) {
        *pcFetched = 0;
    }
    if (cPins == 0) {
        return S_OK;
    }
    std::lock_guard<std::mutex> lock(mutex_);
    if (index_ >= 1 || filter_ == nullptr) {
        return S_FALSE;
    }
    VcamPin* pin = filter_->pin();
    if (pin == nullptr) {
        return S_FALSE;
    }
    pin->AddRef();
    ppPins[0] = static_cast<IPin*>(pin);
    index_ = 1;
    if (pcFetched != nullptr) {
        *pcFetched = 1;
    }
    return (cPins == 1) ? S_OK : S_FALSE;
}

HRESULT STDMETHODCALLTYPE VcamEnumPins::Skip(ULONG cPins) {
    std::lock_guard<std::mutex> lock(mutex_);
    const size_t remaining = (index_ < 1) ? (1 - index_) : 0;
    const size_t skip = std::min<size_t>(cPins, remaining);
    index_ += skip;
    return (skip == cPins) ? S_OK : S_FALSE;
}

HRESULT STDMETHODCALLTYPE VcamEnumPins::Reset() {
    std::lock_guard<std::mutex> lock(mutex_);
    index_ = 0;
    return S_OK;
}

HRESULT STDMETHODCALLTYPE VcamEnumPins::Clone(IEnumPins** ppEnum) {
    if (ppEnum == nullptr) {
        return E_POINTER;
    }
    *ppEnum = nullptr;
    auto* clone = new (std::nothrow) VcamEnumPins(filter_);
    if (clone == nullptr) {
        return E_OUTOFMEMORY;
    }
    {
        std::lock_guard<std::mutex> lock(mutex_);
        clone->index_ = index_;
    }
    *ppEnum = static_cast<IEnumPins*>(clone);
    return S_OK;
}

}  // namespace vcam
