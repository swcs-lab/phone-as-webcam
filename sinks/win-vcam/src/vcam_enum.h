// IEnumMediaTypes / IEnumPins implementations for the virtual camera.
#pragma once

#include <atomic>
#include <cstddef>
#include <mutex>

#include <windows.h>
#include <dshow.h>

namespace vcam {

class VcamFilter;

// Enumerates the static profile table (kVideoProfiles).
class VcamEnumMediaTypes final : public IEnumMediaTypes {
public:
    VcamEnumMediaTypes();

    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID riid, void** ppvObject) override;
    ULONG STDMETHODCALLTYPE AddRef() override;
    ULONG STDMETHODCALLTYPE Release() override;

    HRESULT STDMETHODCALLTYPE Next(ULONG cMediaTypes, AM_MEDIA_TYPE** apMediaTypes, ULONG* pcFetched) override;
    HRESULT STDMETHODCALLTYPE Skip(ULONG cMediaTypes) override;
    HRESULT STDMETHODCALLTYPE Reset() override;
    HRESULT STDMETHODCALLTYPE Clone(IEnumMediaTypes** ppEnum) override;

private:
    ~VcamEnumMediaTypes();

    std::atomic<ULONG> refCount_{1};
    std::mutex mutex_;
    size_t index_ = 0;
};

// Enumerates the filter's single output pin. Holds a reference to the filter.
class VcamEnumPins final : public IEnumPins {
public:
    explicit VcamEnumPins(VcamFilter* filter);

    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID riid, void** ppvObject) override;
    ULONG STDMETHODCALLTYPE AddRef() override;
    ULONG STDMETHODCALLTYPE Release() override;

    HRESULT STDMETHODCALLTYPE Next(ULONG cPins, IPin** ppPins, ULONG* pcFetched) override;
    HRESULT STDMETHODCALLTYPE Skip(ULONG cPins) override;
    HRESULT STDMETHODCALLTYPE Reset() override;
    HRESULT STDMETHODCALLTYPE Clone(IEnumPins** ppEnum) override;

private:
    ~VcamEnumPins();

    std::atomic<ULONG> refCount_{1};
    std::mutex mutex_;
    size_t index_ = 0;
    VcamFilter* filter_ = nullptr;
};

}  // namespace vcam
