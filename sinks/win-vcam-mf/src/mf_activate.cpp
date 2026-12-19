#include "mf_activate.h"

#include <new>

#include "mf_media_source.h"
#include "mf_module.h"

namespace vcam_mf {

MfVcamActivate::MfVcamActivate() {
    ModuleObjectCreated();
    (void)MFCreateAttributes(&store_, 8);
}

MfVcamActivate::~MfVcamActivate() {
    if (cachedSource_ != nullptr) {
        cachedSource_->Release();
    }
    if (store_ != nullptr) {
        store_->Release();
    }
    ModuleObjectDestroyed();
}

HRESULT STDMETHODCALLTYPE MfVcamActivate::QueryInterface(REFIID riid, void** ppv) {
    if (ppv == nullptr) {
        return E_POINTER;
    }
    *ppv = nullptr;
    if (riid == IID_IUnknown || riid == IID_IMFActivate || riid == IID_IMFAttributes) {
        *ppv = static_cast<IMFActivate*>(this);
        AddRef();
        return S_OK;
    }
    return E_NOINTERFACE;
}

ULONG STDMETHODCALLTYPE MfVcamActivate::AddRef() {
    return refCount_.fetch_add(1, std::memory_order_relaxed) + 1;
}

ULONG STDMETHODCALLTYPE MfVcamActivate::Release() {
    const ULONG count = refCount_.fetch_sub(1, std::memory_order_acq_rel) - 1;
    if (count == 0) {
        delete this;
    }
    return count;
}

HRESULT STDMETHODCALLTYPE MfVcamActivate::ActivateObject(REFIID riid, void** ppv) {
    if (ppv == nullptr) {
        return E_POINTER;
    }
    *ppv = nullptr;
    std::lock_guard<std::mutex> lock(mutex_);
    if (store_ == nullptr) {
        return E_OUTOFMEMORY;
    }
    if (cachedSource_ == nullptr) {
        auto* source = new (std::nothrow) MfVcamMediaSource();
        if (source == nullptr) {
            return E_OUTOFMEMORY;
        }
        IUnknown* unknown = nullptr;
        HRESULT hr = source->QueryInterface(IID_PPV_ARGS(&unknown));
        if (SUCCEEDED(hr)) {
            // `unknown` holds one reference; release the constructor reference.
            source->Release();
            hr = source->Initialize(store_);
            if (FAILED(hr)) {
                unknown->Release();
                return hr;
            }
            cachedSource_ = unknown;
        } else {
            source->Release();
            return hr;
        }
    }
    return cachedSource_->QueryInterface(riid, ppv);
}

HRESULT STDMETHODCALLTYPE MfVcamActivate::ShutdownObject() {
    IUnknown* source = nullptr;
    {
        std::lock_guard<std::mutex> lock(mutex_);
        source = cachedSource_;
        cachedSource_ = nullptr;
    }
    if (source != nullptr) {
        IMFMediaSource* mediaSource = nullptr;
        if (SUCCEEDED(source->QueryInterface(IID_PPV_ARGS(&mediaSource)))) {
            (void)mediaSource->Shutdown();
            mediaSource->Release();
        }
        source->Release();
    }
    return S_OK;
}

HRESULT STDMETHODCALLTYPE MfVcamActivate::DetachObject() {
    IUnknown* source = nullptr;
    {
        std::lock_guard<std::mutex> lock(mutex_);
        source = cachedSource_;
        cachedSource_ = nullptr;
    }
    if (source != nullptr) {
        source->Release();
    }
    return S_OK;
}

// ---------------------------------------------------------------------------
// IMFAttributes forwarding
// ---------------------------------------------------------------------------

HRESULT STDMETHODCALLTYPE MfVcamActivate::GetItem(REFGUID guidKey, PROPVARIANT* pValue) {
    return store_ != nullptr ? store_->GetItem(guidKey, pValue) : E_FAIL;
}
HRESULT STDMETHODCALLTYPE MfVcamActivate::GetItemType(REFGUID guidKey, MF_ATTRIBUTE_TYPE* pType) {
    return store_ != nullptr ? store_->GetItemType(guidKey, pType) : E_FAIL;
}
HRESULT STDMETHODCALLTYPE MfVcamActivate::CompareItem(REFGUID guidKey, REFPROPVARIANT Value, BOOL* pbResult) {
    return store_ != nullptr ? store_->CompareItem(guidKey, Value, pbResult) : E_FAIL;
}
HRESULT STDMETHODCALLTYPE MfVcamActivate::Compare(IMFAttributes* pTheirs, MF_ATTRIBUTES_MATCH_TYPE MatchType,
                                                  BOOL* pbResult) {
    return store_ != nullptr ? store_->Compare(pTheirs, MatchType, pbResult) : E_FAIL;
}
HRESULT STDMETHODCALLTYPE MfVcamActivate::GetUINT32(REFGUID guidKey, UINT32* punValue) {
    return store_ != nullptr ? store_->GetUINT32(guidKey, punValue) : E_FAIL;
}
HRESULT STDMETHODCALLTYPE MfVcamActivate::GetUINT64(REFGUID guidKey, UINT64* punValue) {
    return store_ != nullptr ? store_->GetUINT64(guidKey, punValue) : E_FAIL;
}
HRESULT STDMETHODCALLTYPE MfVcamActivate::GetDouble(REFGUID guidKey, double* pfValue) {
    return store_ != nullptr ? store_->GetDouble(guidKey, pfValue) : E_FAIL;
}
HRESULT STDMETHODCALLTYPE MfVcamActivate::GetGUID(REFGUID guidKey, GUID* pguidValue) {
    return store_ != nullptr ? store_->GetGUID(guidKey, pguidValue) : E_FAIL;
}
HRESULT STDMETHODCALLTYPE MfVcamActivate::GetStringLength(REFGUID guidKey, UINT32* pcchLength) {
    return store_ != nullptr ? store_->GetStringLength(guidKey, pcchLength) : E_FAIL;
}
HRESULT STDMETHODCALLTYPE MfVcamActivate::GetString(REFGUID guidKey, LPWSTR pwszValue, UINT32 cchBufSize,
                                                    UINT32* pcchLength) {
    return store_ != nullptr ? store_->GetString(guidKey, pwszValue, cchBufSize, pcchLength) : E_FAIL;
}
HRESULT STDMETHODCALLTYPE MfVcamActivate::GetAllocatedString(REFGUID guidKey, LPWSTR* ppwszValue,
                                                             UINT32* pcchLength) {
    return store_ != nullptr ? store_->GetAllocatedString(guidKey, ppwszValue, pcchLength) : E_FAIL;
}
HRESULT STDMETHODCALLTYPE MfVcamActivate::GetBlobSize(REFGUID guidKey, UINT32* pcbBlobSize) {
    return store_ != nullptr ? store_->GetBlobSize(guidKey, pcbBlobSize) : E_FAIL;
}
HRESULT STDMETHODCALLTYPE MfVcamActivate::GetBlob(REFGUID guidKey, UINT8* pBuf, UINT32 cbBufSize,
                                                  UINT32* pcbBlobSize) {
    return store_ != nullptr ? store_->GetBlob(guidKey, pBuf, cbBufSize, pcbBlobSize) : E_FAIL;
}
HRESULT STDMETHODCALLTYPE MfVcamActivate::GetAllocatedBlob(REFGUID guidKey, UINT8** ppBuf, UINT32* pcbSize) {
    return store_ != nullptr ? store_->GetAllocatedBlob(guidKey, ppBuf, pcbSize) : E_FAIL;
}
HRESULT STDMETHODCALLTYPE MfVcamActivate::GetUnknown(REFGUID guidKey, REFIID riid, LPVOID* ppv) {
    return store_ != nullptr ? store_->GetUnknown(guidKey, riid, ppv) : E_FAIL;
}
HRESULT STDMETHODCALLTYPE MfVcamActivate::SetItem(REFGUID guidKey, REFPROPVARIANT Value) {
    return store_ != nullptr ? store_->SetItem(guidKey, Value) : E_FAIL;
}
HRESULT STDMETHODCALLTYPE MfVcamActivate::DeleteItem(REFGUID guidKey) {
    return store_ != nullptr ? store_->DeleteItem(guidKey) : E_FAIL;
}
HRESULT STDMETHODCALLTYPE MfVcamActivate::DeleteAllItems() {
    return store_ != nullptr ? store_->DeleteAllItems() : E_FAIL;
}
HRESULT STDMETHODCALLTYPE MfVcamActivate::SetUINT32(REFGUID guidKey, UINT32 unValue) {
    return store_ != nullptr ? store_->SetUINT32(guidKey, unValue) : E_FAIL;
}
HRESULT STDMETHODCALLTYPE MfVcamActivate::SetUINT64(REFGUID guidKey, UINT64 unValue) {
    return store_ != nullptr ? store_->SetUINT64(guidKey, unValue) : E_FAIL;
}
HRESULT STDMETHODCALLTYPE MfVcamActivate::SetDouble(REFGUID guidKey, double fValue) {
    return store_ != nullptr ? store_->SetDouble(guidKey, fValue) : E_FAIL;
}
HRESULT STDMETHODCALLTYPE MfVcamActivate::SetGUID(REFGUID guidKey, REFGUID guidValue) {
    return store_ != nullptr ? store_->SetGUID(guidKey, guidValue) : E_FAIL;
}
HRESULT STDMETHODCALLTYPE MfVcamActivate::SetString(REFGUID guidKey, LPCWSTR wszValue) {
    return store_ != nullptr ? store_->SetString(guidKey, wszValue) : E_FAIL;
}
HRESULT STDMETHODCALLTYPE MfVcamActivate::SetBlob(REFGUID guidKey, const UINT8* pBuf, UINT32 cbBufSize) {
    return store_ != nullptr ? store_->SetBlob(guidKey, pBuf, cbBufSize) : E_FAIL;
}
HRESULT STDMETHODCALLTYPE MfVcamActivate::SetUnknown(REFGUID guidKey, IUnknown* pUnknown) {
    return store_ != nullptr ? store_->SetUnknown(guidKey, pUnknown) : E_FAIL;
}
HRESULT STDMETHODCALLTYPE MfVcamActivate::LockStore() {
    return store_ != nullptr ? store_->LockStore() : E_FAIL;
}
HRESULT STDMETHODCALLTYPE MfVcamActivate::UnlockStore() {
    return store_ != nullptr ? store_->UnlockStore() : E_FAIL;
}
HRESULT STDMETHODCALLTYPE MfVcamActivate::GetCount(UINT32* pcItems) {
    return store_ != nullptr ? store_->GetCount(pcItems) : E_FAIL;
}
HRESULT STDMETHODCALLTYPE MfVcamActivate::GetItemByIndex(UINT32 unIndex, GUID* pguidKey, PROPVARIANT* pValue) {
    return store_ != nullptr ? store_->GetItemByIndex(unIndex, pguidKey, pValue) : E_FAIL;
}
HRESULT STDMETHODCALLTYPE MfVcamActivate::CopyAllItems(IMFAttributes* pDest) {
    return store_ != nullptr ? store_->CopyAllItems(pDest) : E_FAIL;
}

// ---------------------------------------------------------------------------
// Class factory
// ---------------------------------------------------------------------------

MfVcamClassFactory::MfVcamClassFactory() {
    ModuleObjectCreated();
}

MfVcamClassFactory::~MfVcamClassFactory() {
    ModuleObjectDestroyed();
}

HRESULT STDMETHODCALLTYPE MfVcamClassFactory::QueryInterface(REFIID riid, void** ppv) {
    if (ppv == nullptr) {
        return E_POINTER;
    }
    *ppv = nullptr;
    if (riid == IID_IUnknown || riid == IID_IClassFactory) {
        *ppv = static_cast<IClassFactory*>(this);
        AddRef();
        return S_OK;
    }
    return E_NOINTERFACE;
}

ULONG STDMETHODCALLTYPE MfVcamClassFactory::AddRef() {
    return refCount_.fetch_add(1, std::memory_order_relaxed) + 1;
}

ULONG STDMETHODCALLTYPE MfVcamClassFactory::Release() {
    const ULONG count = refCount_.fetch_sub(1, std::memory_order_acq_rel) - 1;
    if (count == 0) {
        delete this;
    }
    return count;
}

HRESULT STDMETHODCALLTYPE MfVcamClassFactory::CreateInstance(IUnknown* pUnkOuter, REFIID riid, void** ppv) {
    if (ppv == nullptr) {
        return E_POINTER;
    }
    *ppv = nullptr;
    if (pUnkOuter != nullptr) {
        return CLASS_E_NOAGGREGATION;
    }
    auto* activate = new (std::nothrow) MfVcamActivate();
    if (activate == nullptr) {
        return E_OUTOFMEMORY;
    }
    if (!activate->IsValid()) {
        activate->Release();
        return E_OUTOFMEMORY;
    }
    const HRESULT hr = activate->QueryInterface(riid, ppv);
    activate->Release();
    return hr;
}

HRESULT STDMETHODCALLTYPE MfVcamClassFactory::LockServer(BOOL fLock) {
    ModuleLockServer(fLock != FALSE);
    return S_OK;
}

}  // namespace vcam_mf
