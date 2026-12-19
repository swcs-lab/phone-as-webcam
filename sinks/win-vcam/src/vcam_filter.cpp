#include "vcam_filter.h"

#include <cstring>
#include <cwchar>
#include <new>

#include "vcam_enum.h"

namespace vcam {

// ---------------------------------------------------------------------------
// VcamFilter
// ---------------------------------------------------------------------------

VcamFilter::VcamFilter() {
    pin_ = new (std::nothrow) VcamPin(this);
    if (pin_ != nullptr) {
        g_cObjects.fetch_add(1, std::memory_order_relaxed);
    }
}

VcamFilter::~VcamFilter() {
    if (pin_ != nullptr) {
        pin_->Shutdown();
        delete pin_;
        pin_ = nullptr;
        g_cObjects.fetch_sub(1, std::memory_order_acq_rel);
    }
    {
        std::lock_guard<std::mutex> lock(clockMutex_);
        if (clock_ != nullptr) {
            clock_->Release();
            clock_ = nullptr;
        }
    }
}

HRESULT STDMETHODCALLTYPE VcamFilter::QueryInterface(REFIID riid, void** ppvObject) {
    if (ppvObject == nullptr) {
        return E_POINTER;
    }
    if (riid == __uuidof(IUnknown) || riid == __uuidof(IBaseFilter) || riid == __uuidof(IMediaFilter) ||
        riid == __uuidof(IPersist)) {
        *ppvObject = static_cast<IBaseFilter*>(this);
        AddRef();
        return S_OK;
    }
    if (riid == __uuidof(IAMFilterMiscFlags)) {
        *ppvObject = static_cast<IAMFilterMiscFlags*>(this);
        AddRef();
        return S_OK;
    }
    *ppvObject = nullptr;
    return E_NOINTERFACE;
}

ULONG STDMETHODCALLTYPE VcamFilter::AddRef() {
    return refCount_.fetch_add(1, std::memory_order_relaxed) + 1;
}

ULONG STDMETHODCALLTYPE VcamFilter::Release() {
    const ULONG remaining = refCount_.fetch_sub(1, std::memory_order_acq_rel) - 1;
    if (remaining == 0) {
        delete this;
    }
    return remaining;
}

HRESULT STDMETHODCALLTYPE VcamFilter::GetClassID(CLSID* pClassID) {
    if (pClassID == nullptr) {
        return E_POINTER;
    }
    *pClassID = kClsidVcamFilter;
    return S_OK;
}

HRESULT STDMETHODCALLTYPE VcamFilter::Stop() {
    return pin_ != nullptr ? pin_->Stop() : E_UNEXPECTED;
}

HRESULT STDMETHODCALLTYPE VcamFilter::Pause() {
    return pin_ != nullptr ? pin_->Pause() : E_UNEXPECTED;
}

HRESULT STDMETHODCALLTYPE VcamFilter::Run(REFERENCE_TIME tStart) {
    (void)tStart;  // live source: stream timestamps start at zero
    return pin_ != nullptr ? pin_->Run() : E_UNEXPECTED;
}

HRESULT STDMETHODCALLTYPE VcamFilter::GetState(DWORD dwMilliseconds, FILTER_STATE* State) {
    return pin_ != nullptr ? pin_->GetState(dwMilliseconds, State) : E_UNEXPECTED;
}

HRESULT STDMETHODCALLTYPE VcamFilter::SetSyncSource(IReferenceClock* pClock) {
    IReferenceClock* old = nullptr;
    {
        std::lock_guard<std::mutex> lock(clockMutex_);
        if (pClock != nullptr) {
            pClock->AddRef();
        }
        old = clock_;
        clock_ = pClock;
    }
    if (old != nullptr) {
        old->Release();
    }
    return S_OK;
}

HRESULT STDMETHODCALLTYPE VcamFilter::GetSyncSource(IReferenceClock** ppClock) {
    if (ppClock == nullptr) {
        return E_POINTER;
    }
    std::lock_guard<std::mutex> lock(clockMutex_);
    *ppClock = clock_;
    if (clock_ != nullptr) {
        clock_->AddRef();
    }
    return S_OK;
}

HRESULT STDMETHODCALLTYPE VcamFilter::EnumPins(IEnumPins** ppEnum) {
    if (ppEnum == nullptr) {
        return E_POINTER;
    }
    auto* enumerator = new (std::nothrow) VcamEnumPins(this);
    if (enumerator == nullptr) {
        *ppEnum = nullptr;
        return E_OUTOFMEMORY;
    }
    *ppEnum = static_cast<IEnumPins*>(enumerator);
    return S_OK;
}

HRESULT STDMETHODCALLTYPE VcamFilter::FindPin(LPCWSTR Id, IPin** ppPin) {
    if (Id == nullptr || ppPin == nullptr) {
        return E_POINTER;
    }
    *ppPin = nullptr;
    if (pin_ != nullptr && std::wcscmp(Id, kPinId) == 0) {
        pin_->AddRef();
        *ppPin = static_cast<IPin*>(pin_);
        return S_OK;
    }
    return VFW_E_NOT_FOUND;
}

HRESULT STDMETHODCALLTYPE VcamFilter::QueryFilterInfo(FILTER_INFO* pInfo) {
    if (pInfo == nullptr) {
        return E_POINTER;
    }
    std::lock_guard<std::mutex> lock(graphMutex_);
    std::memset(pInfo, 0, sizeof(*pInfo));
    const wchar_t* name = filterName_.empty() ? kFriendlyName : filterName_.c_str();
    wcsncpy_s(pInfo->achName, name, _TRUNCATE);
    pInfo->pGraph = graph_;
    if (pInfo->pGraph != nullptr) {
        pInfo->pGraph->AddRef();
    }
    return S_OK;
}

HRESULT STDMETHODCALLTYPE VcamFilter::JoinFilterGraph(IFilterGraph* pGraph, LPCWSTR pName) {
    std::lock_guard<std::mutex> lock(graphMutex_);
    graph_ = pGraph;  // not reference counted per IBaseFilter::JoinFilterGraph
    if (pName != nullptr) {
        filterName_ = pName;
    } else {
        filterName_.clear();
    }
    return S_OK;
}

HRESULT STDMETHODCALLTYPE VcamFilter::QueryVendorInfo(LPWSTR* pVendorInfo) {
    if (pVendorInfo != nullptr) {
        *pVendorInfo = nullptr;
    }
    return E_NOTIMPL;
}

// ---------------------------------------------------------------------------
// VcamClassFactory
// ---------------------------------------------------------------------------

VcamClassFactory::VcamClassFactory() {
    g_cObjects.fetch_add(1, std::memory_order_relaxed);
}

HRESULT STDMETHODCALLTYPE VcamClassFactory::QueryInterface(REFIID riid, void** ppvObject) {
    if (ppvObject == nullptr) {
        return E_POINTER;
    }
    if (riid == __uuidof(IUnknown) || riid == __uuidof(IClassFactory)) {
        *ppvObject = static_cast<IClassFactory*>(this);
        AddRef();
        return S_OK;
    }
    *ppvObject = nullptr;
    return E_NOINTERFACE;
}

ULONG STDMETHODCALLTYPE VcamClassFactory::AddRef() {
    return refCount_.fetch_add(1, std::memory_order_relaxed) + 1;
}

ULONG STDMETHODCALLTYPE VcamClassFactory::Release() {
    const ULONG remaining = refCount_.fetch_sub(1, std::memory_order_acq_rel) - 1;
    if (remaining == 0) {
        g_cObjects.fetch_sub(1, std::memory_order_acq_rel);
        delete this;
    }
    return remaining;
}

HRESULT STDMETHODCALLTYPE VcamClassFactory::CreateInstance(IUnknown* pUnkOuter, REFIID riid, void** ppvObject) {
    if (ppvObject == nullptr) {
        return E_POINTER;
    }
    *ppvObject = nullptr;
    if (pUnkOuter != nullptr) {
        return CLASS_E_NOAGGREGATION;
    }
    VcamFilter* filter = nullptr;
    try {
        filter = new (std::nothrow) VcamFilter();
    } catch (...) {
        // e.g. std::bad_alloc from a member constructor; never let a C++
        // exception cross the COM boundary.
        return E_OUTOFMEMORY;
    }
    if (filter == nullptr) {
        return E_OUTOFMEMORY;
    }
    if (filter->pin() == nullptr) {
        filter->Release();
        return E_OUTOFMEMORY;
    }
    const HRESULT hr = filter->QueryInterface(riid, ppvObject);
    filter->Release();
    return hr;
}

HRESULT STDMETHODCALLTYPE VcamClassFactory::LockServer(BOOL fLock) {
    if (fLock) {
        g_cObjects.fetch_add(1, std::memory_order_relaxed);
    } else {
        g_cObjects.fetch_sub(1, std::memory_order_acq_rel);
    }
    return S_OK;
}

}  // namespace vcam
