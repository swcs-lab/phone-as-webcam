// Outpaw Microphone - clean-room macOS CoreAudio Audio Server Plug-in (HAL plug-in).
//
// Exposes a single input-only virtual audio device named "Outpaw Microphone" that
// reads 48 kHz mono float32 PCM from the POSIX shared-memory ring "/pawaudio0",
// written by the Outpaw host, and presents it to macOS clients as a 48 kHz,
// 2-channel, interleaved float32 LPCM microphone.
//
// Implemented from the public <CoreAudio/AudioServerPlugIn.h> API contract only.
// See NOTES.md for the shared-memory layout, build/install steps and known gaps.

#include <CoreAudio/AudioServerPlugIn.h>
#include <CoreAudio/AudioHardware.h>
#include <CoreFoundation/CoreFoundation.h>
#include <CoreFoundation/CFPlugInCOM.h>

#include <mach/mach_time.h>

#include <fcntl.h>
#include <pthread.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <unistd.h>

#include <cstddef>
#include <cstdint>
#include <cstring>

#ifndef E_NOINTERFACE
#define E_NOINTERFACE ((HRESULT)0x80004002L)
#endif

// ---------------------------------------------------------------------------
// Identity (Outpaw-owned identifiers only)
// ---------------------------------------------------------------------------

#define OUTPAW_BUNDLE_ID     "dev.phoneaswebcam.mic"
#define OUTPAW_DEVICE_NAME   "Outpaw Microphone"
#define OUTPAW_MANUFACTURER  "Outpaw"
#define OUTPAW_DEVICE_UID    "dev.phoneaswebcam.mic.device0"
#define OUTPAW_MODEL_UID     "dev.phoneaswebcam.mic.device0"
#define OUTPAW_SHM_NAME      "/pawaudio0"

namespace {

// ---------------------------------------------------------------------------
// Audio object IDs
// ---------------------------------------------------------------------------

constexpr AudioObjectID kObjectID_PlugIn      = kAudioObjectPlugInObject;  // 1
constexpr AudioObjectID kObjectID_Device      = 2;
constexpr AudioObjectID kObjectID_StreamInput = 3;

constexpr AudioObjectPropertyElement kElementMain = 0;

// Custom software volume property on the device (Float32, 0.0 .. 1.0).
// FourCC 'pvol' as a numeric literal to avoid multi-character-constant warnings.
constexpr AudioObjectPropertySelector kOutpawPropertyVolume = 0x70766F6Cu;

// ---------------------------------------------------------------------------
// Shared-memory contract with the Rust host
// ---------------------------------------------------------------------------
//
// All integers are native little-endian (u32) at a 4-byte aligned offset.
//
//   offset  0  magic            u32   0x50415741 (memory bytes 41 57 41 50)
//   offset  4  version          u32   2
//   offset  8  sample_rate      u32   48000
//   offset 12  channels         u32   1
//   offset 16  capacity_frames  u32   48000
//   offset 20  flags            u32   bit 0 = host streaming enabled
//   offset 24  write_pos        u32   monotonic frames written (release store)
//   offset 28  reserved         u32[9] zero
//   offset 64  samples          f32[capacity_frames], logical index i at ring[i % capacity]
//
// Mapping size = 64 + 48000 * 4 = 192064 bytes.

constexpr char     kPawaShmName[]        = OUTPAW_SHM_NAME;
constexpr uint32_t kPawaMagic            = 0x50415741u;
constexpr uint32_t kPawaVersion          = 2u;
constexpr uint32_t kPawaSampleRate       = 48000u;
constexpr uint32_t kPawaChannels         = 1u;
constexpr uint32_t kPawaCapacityFrames   = 48000u;
constexpr uint32_t kPawaFlagHostStreaming = 1u << 0;
constexpr size_t   kPawaHeaderBytes      = 64u;
constexpr size_t   kPawaMappingBytes     = kPawaHeaderBytes + static_cast<size_t>(kPawaCapacityFrames) * sizeof(float);  // 192064

// Latency bound for the jitter buffer: 12000 frames = 250 ms at 48 kHz.
constexpr uint32_t kMaxBufferedFrames = kPawaCapacityFrames / 4u;

struct OutpawAudioHeader {
    uint32_t magic;
    uint32_t version;
    uint32_t sample_rate;
    uint32_t channels;
    uint32_t capacity_frames;
    uint32_t flags;
    uint32_t write_pos;
    uint32_t reserved[9];
};

static_assert(sizeof(OutpawAudioHeader) == kPawaHeaderBytes, "shared-memory header must be 64 bytes");
static_assert(offsetof(OutpawAudioHeader, flags) == 20, "flags must live at byte offset 20");
static_assert(offsetof(OutpawAudioHeader, write_pos) == 24, "write_pos must live at byte offset 24");
static_assert(kPawaMappingBytes == 192064u, "mapping size must be 192064 bytes");

struct AudioRing {
    OutpawAudioHeader* header;
    uint32_t*          samples;  // ring buffer viewed as raw 32-bit float words
};

// ---------------------------------------------------------------------------
// Audio device clock constants
// ---------------------------------------------------------------------------

// Number of frames between successive zero timestamps. Must be >= 10923 on
// macOS 12+; 16384 frames is ~341 ms at 48 kHz.
constexpr UInt32 kDeviceZeroTimeStampPeriod = 16384u;

// Stereo AudioChannelLayout blob size (two channel descriptions).
constexpr UInt32 kStereoChannelLayoutSize =
    static_cast<UInt32>(offsetof(AudioChannelLayout, mChannelDescriptions) + 2u * sizeof(AudioChannelDescription));

// ---------------------------------------------------------------------------
// Globals
// ---------------------------------------------------------------------------

// Driver state. The plug-in is a singleton, as required by the HAL.
AudioServerPlugInDriverInterface* gInterfacePtr = nullptr;
AudioServerPlugInDriverInterface** gDriverRef  = nullptr;
ULONG gRefCount = 1;

pthread_mutex_t gStateMutex = PTHREAD_MUTEX_INITIALIZER;  // device/stream state, shm attach
pthread_mutex_t gClockMutex = PTHREAD_MUTEX_INITIALIZER;  // zero-timestamp anchor

AudioServerPlugInHostRef gHost = nullptr;

// Device / stream state (guarded by gStateMutex, except as noted).
UInt32 gRunningClients    = 0;
bool   gStreamInputActive = true;

// Clock state (guarded by gClockMutex).
uint64_t gClockAnchorHostTime   = 0;
uint64_t gClockTimestampIndex   = 0;
double   gHostTicksPerFrame     = 0.0;

// Shared-memory ring. gActiveRing is null until a valid mapping exists; it is
// published with release semantics and read with acquire semantics by IO.
AudioRing gRingStorage = {nullptr, nullptr};
AudioRing* gActiveRing = nullptr;

// IO-thread-only state (reset through gReadResetRequested before IO starts).
uint32_t gReadPos           = 0;
uint32_t gLastSeenWritePos  = 0;

// Lock-free hand-off between control threads and the IO thread.
uint32_t gReadResetRequested = 1;         // nonzero => reset read_pos to write_pos on next IO
uint32_t gVolumeBits         = 0x3F800000u;  // 1.0f

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

static inline float FloatFromBits(uint32_t bits)
{
    float value;
    std::memcpy(&value, &bits, sizeof(value));
    return value;
}

static inline uint32_t FloatToBits(float value)
{
    uint32_t bits;
    std::memcpy(&bits, &value, sizeof(bits));
    return bits;
}

static inline float LoadVolume()
{
    const uint32_t bits = __atomic_load_n(&gVolumeBits, __ATOMIC_RELAXED);
    return FloatFromBits(bits);
}

static inline void StoreVolume(float value)
{
    const uint32_t bits = FloatToBits(value);
    __atomic_store_n(&gVolumeBits, bits, __ATOMIC_RELAXED);
}

static inline void RequestReadReset()
{
    __atomic_store_n(&gReadResetRequested, 1u, __ATOMIC_RELEASE);
}

static inline bool ScopeAllowsInput(AudioObjectPropertyScope scope)
{
    return scope == kAudioObjectPropertyScopeGlobal ||
           scope == kAudioObjectPropertyScopeInput ||
           scope == kAudioObjectPropertyScopeWildcard;
}

// Returns true when an OwnedObjects-style class qualifier (array of
// AudioClassID) accepts the given class. An absent or malformed qualifier is
// treated as "match everything" to stay tolerant of callers.
static bool QualifierMatchesClass(const void* qualifierData, UInt32 qualifierSize, AudioClassID classID)
{
    if (qualifierSize == 0 || qualifierData == nullptr) {
        return true;
    }
    if ((qualifierSize % sizeof(AudioClassID)) != 0) {
        return true;
    }
    const UInt32 count = qualifierSize / static_cast<UInt32>(sizeof(AudioClassID));
    const uint8_t* bytes = static_cast<const uint8_t*>(qualifierData);
    for (UInt32 i = 0; i < count; ++i) {
        AudioClassID id = 0;
        std::memcpy(&id, bytes + static_cast<size_t>(i) * sizeof(AudioClassID), sizeof(id));
        if (id == classID || id == kAudioObjectClassID || id == kAudioObjectClassIDWildcard) {
            return true;
        }
    }
    return false;
}

static AudioStreamBasicDescription MakeStreamFormat()
{
    AudioStreamBasicDescription format;
    std::memset(&format, 0, sizeof(format));
    format.mSampleRate       = static_cast<Float64>(kPawaSampleRate);
    format.mFormatID         = kAudioFormatLinearPCM;
    format.mFormatFlags      = static_cast<AudioFormatFlags>(kAudioFormatFlagIsFloat |
                                                             kAudioFormatFlagIsPacked |
                                                             kAudioFormatFlagsNativeEndian);
    format.mBytesPerPacket   = 8;
    format.mFramesPerPacket  = 1;
    format.mBytesPerFrame    = 8;
    format.mChannelsPerFrame = 2;
    format.mBitsPerChannel   = 32;
    format.mReserved         = 0;
    return format;
}

static bool FormatIsSupported(const AudioStreamBasicDescription& format)
{
    const AudioStreamBasicDescription supported = MakeStreamFormat();
    return format.mSampleRate == supported.mSampleRate &&
           format.mFormatID == supported.mFormatID &&
           format.mFormatFlags == supported.mFormatFlags &&
           format.mBytesPerPacket == supported.mBytesPerPacket &&
           format.mFramesPerPacket == supported.mFramesPerPacket &&
           format.mBytesPerFrame == supported.mBytesPerFrame &&
           format.mChannelsPerFrame == supported.mChannelsPerFrame &&
           format.mBitsPerChannel == supported.mBitsPerChannel;
}

static AudioStreamRangedDescription MakeRangedFormat()
{
    AudioStreamRangedDescription description;
    std::memset(&description, 0, sizeof(description));
    description.mFormat = MakeStreamFormat();
    description.mSampleRateRange.mMinimum = static_cast<Float64>(kPawaSampleRate);
    description.mSampleRateRange.mMaximum = static_cast<Float64>(kPawaSampleRate);
    return description;
}

template <typename T>
static OSStatus WriteScalar(void* outData, UInt32 inDataSize, UInt32* outDataSize, const T& value)
{
    if (outData == nullptr || outDataSize == nullptr) {
        return kAudioHardwareIllegalOperationError;
    }
    if (inDataSize < sizeof(T)) {
        return kAudioHardwareBadPropertySizeError;
    }
    std::memcpy(outData, &value, sizeof(T));
    *outDataSize = static_cast<UInt32>(sizeof(T));
    return kAudioHardwareNoError;
}

static OSStatus WriteObjectList(void* outData, UInt32 inDataSize, UInt32* outDataSize,
                                const AudioObjectID* ids, UInt32 count)
{
    if (outData == nullptr || outDataSize == nullptr) {
        return kAudioHardwareIllegalOperationError;
    }
    const UInt32 capacity = inDataSize / static_cast<UInt32>(sizeof(AudioObjectID));
    const UInt32 toWrite = (count < capacity) ? count : capacity;
    if (toWrite > 0) {
        std::memcpy(outData, ids, static_cast<size_t>(toWrite) * sizeof(AudioObjectID));
    }
    *outDataSize = toWrite * static_cast<UInt32>(sizeof(AudioObjectID));
    return kAudioHardwareNoError;
}

static void NotifyPropertiesChanged(AudioObjectID objectID, AudioObjectPropertySelector selector,
                                    AudioObjectPropertyScope scope, AudioObjectPropertyElement element)
{
    AudioServerPlugInHostRef host = __atomic_load_n(&gHost, __ATOMIC_ACQUIRE);
    if (host == nullptr) {
        return;
    }
    AudioObjectPropertyAddress address;
    address.mSelector = selector;
    address.mScope    = scope;
    address.mElement  = element;
    host->PropertiesChanged(host, objectID, 1, &address);
}

// ---------------------------------------------------------------------------
// Shared-memory attach / setup
// ---------------------------------------------------------------------------
//
// Called from Initialize() and from StartIO() with gStateMutex held. On
// success gActiveRing is published. Never called from the IO callback.

static bool AttachSharedRing()
{
    if (__atomic_load_n(&gActiveRing, __ATOMIC_ACQUIRE) != nullptr) {
        return true;
    }

    const int fd = shm_open(kPawaShmName, O_CREAT | O_RDWR, 0666);
    if (fd >= 0) {
        // coreaudiod runs as a different user than the host app; make sure the
        // segment stays world read/write regardless of the service umask so
        // the host can attach with O_RDWR.
        (void)fchmod(fd, 0666);
    }
    if (fd < 0) {
        return false;
    }

    struct stat status;
    if (fstat(fd, &status) != 0) {
        close(fd);
        return false;
    }
    if (status.st_size != static_cast<off_t>(kPawaMappingBytes)) {
        if (ftruncate(fd, static_cast<off_t>(kPawaMappingBytes)) != 0) {
            close(fd);
            return false;
        }
    }

    void* const base = mmap(nullptr, kPawaMappingBytes, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    close(fd);
    if (base == MAP_FAILED) {
        return false;
    }

    OutpawAudioHeader* const header = static_cast<OutpawAudioHeader*>(base);

    bool needsReset = false;
    if (__atomic_load_n(&header->magic, __ATOMIC_ACQUIRE) != kPawaMagic) {
        needsReset = true;
    } else if (header->version != kPawaVersion ||
               header->sample_rate != kPawaSampleRate ||
               header->channels != kPawaChannels ||
               header->capacity_frames != kPawaCapacityFrames) {
        // Incompatible or corrupt header: reset the whole segment.
        needsReset = true;
    }

    if (needsReset) {
        std::memset(base, 0, kPawaMappingBytes);
        header->version         = kPawaVersion;
        header->sample_rate     = kPawaSampleRate;
        header->channels        = kPawaChannels;
        header->capacity_frames = kPawaCapacityFrames;
        header->flags           = 0;
        __atomic_store_n(&header->write_pos, 0u, __ATOMIC_RELEASE);
        // Publish the magic last so a concurrent writer never sees a
        // half-initialized header with a valid magic.
        __atomic_store_n(&header->magic, kPawaMagic, __ATOMIC_RELEASE);
    }

    gRingStorage.header  = header;
    gRingStorage.samples = reinterpret_cast<uint32_t*>(static_cast<uint8_t*>(base) + kPawaHeaderBytes);
    __atomic_store_n(&gActiveRing, &gRingStorage, __ATOMIC_RELEASE);
    return true;
}

// ---------------------------------------------------------------------------
// Real-time input rendering (ReadInput)
// ---------------------------------------------------------------------------
//
// No allocation, no locks, no syscalls. Bounded by `frames`.

static void FillSilence(float* out, UInt32 frames)
{
    std::memset(out, 0, static_cast<size_t>(frames) * 2u * sizeof(float));
}

static void RenderInputAudio(float* out, UInt32 frames)
{
    if (out == nullptr || frames == 0) {
        return;
    }

    AudioRing* const ring = __atomic_load_n(&gActiveRing, __ATOMIC_ACQUIRE);
    const bool resetRequested = (__atomic_exchange_n(&gReadResetRequested, 0u, __ATOMIC_ACQ_REL) != 0u);

    if (ring == nullptr) {
        FillSilence(out, frames);
        return;
    }

    OutpawAudioHeader* const header = ring->header;
    const uint32_t writePos = __atomic_load_n(&header->write_pos, __ATOMIC_ACQUIRE);
    const uint32_t flags    = __atomic_load_n(&header->flags, __ATOMIC_ACQUIRE);

    if (resetRequested) {
        gReadPos          = writePos;
        gLastSeenWritePos = writePos;
    }

    if ((flags & kPawaFlagHostStreaming) == 0u) {
        // Host is not streaming: output silence and keep aligned with the writer.
        FillSilence(out, frames);
        gReadPos          = writePos;
        gLastSeenWritePos = writePos;
        return;
    }

    // A large backwards jump in write_pos (signed comparison, so a normal
    // u32 wrap looks like a small positive step) means the writer restarted
    // and reset its counter.
    if (static_cast<int32_t>(writePos - gLastSeenWritePos) < 0) {
        gReadPos = writePos;
    }
    gLastSeenWritePos = writePos;

    const uint32_t available = writePos - gReadPos;  // wrapping 32-bit arithmetic
    if (available > kMaxBufferedFrames) {
        // Writer lapped the reader or latency drifted above the bound: drop the
        // oldest audio and keep at most 250 ms queued.
        gReadPos = writePos - kMaxBufferedFrames;
    }

    const float volume = LoadVolume();
    uint32_t readPos = gReadPos;
    float* dst = out;

    for (UInt32 i = 0; i < frames; ++i) {
        if (readPos != writePos) {
            const uint32_t ringIndex  = readPos % kPawaCapacityFrames;
            const uint32_t sampleBits = __atomic_load_n(&ring->samples[ringIndex], __ATOMIC_RELAXED);
            const float sample        = FloatFromBits(sampleBits) * volume;
            dst[0] = sample;
            dst[1] = sample;
            ++readPos;
        } else {
            // Underrun: emit silence and hold read_pos at write_pos so fresh
            // samples play with minimal delay once the writer resumes.
            dst[0] = 0.0f;
            dst[1] = 0.0f;
        }
        dst += 2;
    }

    gReadPos = readPos;
}

// ---------------------------------------------------------------------------
// Property helpers: AudioPlugIn object
// ---------------------------------------------------------------------------

static Boolean PlugInHasProperty(const AudioObjectPropertyAddress* address)
{
    switch (address->mSelector) {
        case kAudioObjectPropertyBaseClass:
        case kAudioObjectPropertyClass:
        case kAudioObjectPropertyOwner:
        case kAudioObjectPropertyName:
        case kAudioObjectPropertyManufacturer:
        case kAudioObjectPropertyOwnedObjects:
        case kAudioPlugInPropertyBundleID:
        case kAudioPlugInPropertyDeviceList:
        case kAudioPlugInPropertyTranslateUIDToDevice:
        case kAudioPlugInPropertyBoxList:
        case kAudioPlugInPropertyTranslateUIDToBox:
        case kAudioPlugInPropertyResourceBundle:
            return true;
        default:
            return false;
    }
}

static UInt32 PlugInOwnedDeviceCount(const AudioObjectPropertyAddress* address,
                                     const void* qualifierData, UInt32 qualifierSize)
{
    if (address->mScope != kAudioObjectPropertyScopeGlobal &&
        address->mScope != kAudioObjectPropertyScopeWildcard) {
        return 0;
    }
    return QualifierMatchesClass(qualifierData, qualifierSize, kAudioDeviceClassID) ? 1u : 0u;
}

static OSStatus PlugInGetPropertyDataSize(const AudioObjectPropertyAddress* address,
                                          UInt32 qualifierSize, const void* qualifierData,
                                          UInt32* outDataSize)
{
    switch (address->mSelector) {
        case kAudioObjectPropertyBaseClass:
        case kAudioObjectPropertyClass:
            *outDataSize = sizeof(AudioClassID);
            return kAudioHardwareNoError;

        case kAudioObjectPropertyOwner:
        case kAudioPlugInPropertyTranslateUIDToDevice:
        case kAudioPlugInPropertyTranslateUIDToBox:
            *outDataSize = sizeof(AudioObjectID);
            return kAudioHardwareNoError;

        case kAudioObjectPropertyName:
        case kAudioObjectPropertyManufacturer:
        case kAudioPlugInPropertyBundleID:
        case kAudioPlugInPropertyResourceBundle:
            *outDataSize = sizeof(CFStringRef);
            return kAudioHardwareNoError;

        case kAudioObjectPropertyOwnedObjects:
            *outDataSize = PlugInOwnedDeviceCount(address, qualifierData, qualifierSize) *
                           static_cast<UInt32>(sizeof(AudioObjectID));
            return kAudioHardwareNoError;

        case kAudioPlugInPropertyDeviceList:
            *outDataSize = static_cast<UInt32>(sizeof(AudioObjectID));
            return kAudioHardwareNoError;

        case kAudioPlugInPropertyBoxList:
            *outDataSize = 0;
            return kAudioHardwareNoError;

        default:
            return kAudioHardwareUnknownPropertyError;
    }
}

static OSStatus PlugInGetPropertyData(const AudioObjectPropertyAddress* address,
                                      UInt32 qualifierSize, const void* qualifierData,
                                      UInt32 inDataSize, UInt32* outDataSize, void* outData)
{
    switch (address->mSelector) {
        case kAudioObjectPropertyBaseClass:
            return WriteScalar<AudioClassID>(outData, inDataSize, outDataSize, kAudioObjectClassID);

        case kAudioObjectPropertyClass:
            return WriteScalar<AudioClassID>(outData, inDataSize, outDataSize, kAudioPlugInClassID);

        case kAudioObjectPropertyOwner:
            return WriteScalar<AudioObjectID>(outData, inDataSize, outDataSize, kAudioObjectUnknown);

        case kAudioObjectPropertyName:
            return WriteScalar<CFStringRef>(outData, inDataSize, outDataSize, CFSTR(OUTPAW_DEVICE_NAME));

        case kAudioObjectPropertyManufacturer:
            return WriteScalar<CFStringRef>(outData, inDataSize, outDataSize, CFSTR(OUTPAW_MANUFACTURER));

        case kAudioObjectPropertyOwnedObjects: {
            const UInt32 count = PlugInOwnedDeviceCount(address, qualifierData, qualifierSize);
            const AudioObjectID ids[1] = {kObjectID_Device};
            return WriteObjectList(outData, inDataSize, outDataSize, ids, count);
        }

        case kAudioPlugInPropertyBundleID:
            return WriteScalar<CFStringRef>(outData, inDataSize, outDataSize, CFSTR(OUTPAW_BUNDLE_ID));

        case kAudioPlugInPropertyDeviceList: {
            const AudioObjectID ids[1] = {kObjectID_Device};
            return WriteObjectList(outData, inDataSize, outDataSize, ids, 1u);
        }

        case kAudioPlugInPropertyTranslateUIDToDevice: {
            if (inDataSize < sizeof(AudioObjectID)) {
                return kAudioHardwareBadPropertySizeError;
            }
            if (qualifierData == nullptr || qualifierSize != sizeof(CFStringRef) || outData == nullptr) {
                return kAudioHardwareBadPropertySizeError;
            }
            CFStringRef requested = nullptr;
            std::memcpy(&requested, qualifierData, sizeof(requested));
            AudioObjectID result = kAudioObjectUnknown;
            if (requested != nullptr &&
                CFStringCompare(requested, CFSTR(OUTPAW_DEVICE_UID), 0) == kCFCompareEqualTo) {
                result = kObjectID_Device;
            }
            std::memcpy(outData, &result, sizeof(result));
            *outDataSize = sizeof(AudioObjectID);
            return kAudioHardwareNoError;
        }

        case kAudioPlugInPropertyBoxList:
            *outDataSize = 0;
            return kAudioHardwareNoError;

        case kAudioPlugInPropertyTranslateUIDToBox:
            return WriteScalar<AudioObjectID>(outData, inDataSize, outDataSize, kAudioObjectUnknown);

        case kAudioPlugInPropertyResourceBundle:
            return WriteScalar<CFStringRef>(outData, inDataSize, outDataSize, CFSTR(""));

        default:
            return kAudioHardwareUnknownPropertyError;
    }
}

// ---------------------------------------------------------------------------
// Property helpers: AudioDevice object
// ---------------------------------------------------------------------------

static Boolean DeviceHasProperty(const AudioObjectPropertyAddress* address)
{
    switch (address->mSelector) {
        case kAudioObjectPropertyBaseClass:
        case kAudioObjectPropertyClass:
        case kAudioObjectPropertyOwner:
        case kAudioObjectPropertyName:
        case kAudioObjectPropertyModelName:
        case kAudioObjectPropertyManufacturer:
        case kAudioObjectPropertyOwnedObjects:
        case kAudioDevicePropertyDeviceUID:
        case kAudioDevicePropertyModelUID:
        case kAudioDevicePropertyTransportType:
        case kAudioDevicePropertyRelatedDevices:
        case kAudioDevicePropertyClockDomain:
        case kAudioDevicePropertyDeviceIsAlive:
        case kAudioDevicePropertyDeviceIsRunning:
        case kAudioDevicePropertyDeviceIsRunningSomewhere:
        case kAudioDevicePropertyDeviceCanBeDefaultDevice:
        case kAudioDevicePropertyDeviceCanBeDefaultSystemDevice:
        case kAudioDevicePropertyLatency:
        case kAudioDevicePropertyStreams:
        case kAudioObjectPropertyControlList:
        case kAudioDevicePropertySafetyOffset:
        case kAudioDevicePropertyNominalSampleRate:
        case kAudioDevicePropertyAvailableNominalSampleRates:
        case kAudioDevicePropertyIsHidden:
        case kAudioDevicePropertyPreferredChannelsForStereo:
        case kAudioDevicePropertyPreferredChannelLayout:
        case kAudioDevicePropertyZeroTimeStampPeriod:
        case kOutpawPropertyVolume:
            return true;
        default:
            return false;
    }
}

static UInt32 DeviceOwnedStreamCount(const AudioObjectPropertyAddress* address,
                                     const void* qualifierData, UInt32 qualifierSize)
{
    if (!ScopeAllowsInput(address->mScope)) {
        return 0;
    }
    return QualifierMatchesClass(qualifierData, qualifierSize, kAudioStreamClassID) ? 1u : 0u;
}

static UInt32 DeviceInputStreamCount(AudioObjectPropertyScope scope)
{
    return ScopeAllowsInput(scope) ? 1u : 0u;
}

static OSStatus DeviceGetPropertyDataSize(const AudioObjectPropertyAddress* address,
                                          UInt32 qualifierSize, const void* qualifierData,
                                          UInt32* outDataSize)
{
    switch (address->mSelector) {
        case kAudioObjectPropertyBaseClass:
        case kAudioObjectPropertyClass:
            *outDataSize = sizeof(AudioClassID);
            return kAudioHardwareNoError;

        case kAudioDevicePropertyDeviceIsAlive:
            *outDataSize = sizeof(UInt32);
            return kAudioHardwareNoError;

        case kAudioObjectPropertyOwner:
        case kAudioDevicePropertyTransportType:
        case kAudioDevicePropertyClockDomain:
        case kAudioDevicePropertyDeviceIsRunning:
        case kAudioDevicePropertyDeviceIsRunningSomewhere:
        case kAudioDevicePropertyDeviceCanBeDefaultDevice:
        case kAudioDevicePropertyDeviceCanBeDefaultSystemDevice:
        case kAudioDevicePropertyLatency:
        case kAudioDevicePropertySafetyOffset:
        case kAudioDevicePropertyIsHidden:
        case kAudioDevicePropertyZeroTimeStampPeriod:
            *outDataSize = sizeof(UInt32);
            return kAudioHardwareNoError;

        case kOutpawPropertyVolume:
            *outDataSize = sizeof(Float32);
            return kAudioHardwareNoError;

        case kAudioObjectPropertyName:
        case kAudioObjectPropertyModelName:
        case kAudioObjectPropertyManufacturer:
        case kAudioDevicePropertyDeviceUID:
        case kAudioDevicePropertyModelUID:
            *outDataSize = sizeof(CFStringRef);
            return kAudioHardwareNoError;

        case kAudioObjectPropertyOwnedObjects:
            *outDataSize = DeviceOwnedStreamCount(address, qualifierData, qualifierSize) *
                           static_cast<UInt32>(sizeof(AudioObjectID));
            return kAudioHardwareNoError;

        case kAudioDevicePropertyRelatedDevices:
            *outDataSize = static_cast<UInt32>(sizeof(AudioObjectID));
            return kAudioHardwareNoError;

        case kAudioDevicePropertyStreams:
            *outDataSize = DeviceInputStreamCount(address->mScope) *
                           static_cast<UInt32>(sizeof(AudioObjectID));
            return kAudioHardwareNoError;

        case kAudioObjectPropertyControlList:
            *outDataSize = 0;
            return kAudioHardwareNoError;

        case kAudioDevicePropertyNominalSampleRate:
            *outDataSize = sizeof(Float64);
            return kAudioHardwareNoError;

        case kAudioDevicePropertyAvailableNominalSampleRates:
            *outDataSize = sizeof(AudioValueRange);
            return kAudioHardwareNoError;

        case kAudioDevicePropertyPreferredChannelsForStereo:
            *outDataSize = 2u * static_cast<UInt32>(sizeof(UInt32));
            return kAudioHardwareNoError;

        case kAudioDevicePropertyPreferredChannelLayout:
            *outDataSize = kStereoChannelLayoutSize;
            return kAudioHardwareNoError;

        default:
            return kAudioHardwareUnknownPropertyError;
    }
}

static OSStatus DeviceGetPropertyData(const AudioObjectPropertyAddress* address,
                                      UInt32 qualifierSize, const void* qualifierData,
                                      UInt32 inDataSize, UInt32* outDataSize, void* outData)
{
    switch (address->mSelector) {
        case kAudioObjectPropertyBaseClass:
            return WriteScalar<AudioClassID>(outData, inDataSize, outDataSize, kAudioObjectClassID);

        case kAudioObjectPropertyClass:
            return WriteScalar<AudioClassID>(outData, inDataSize, outDataSize, kAudioDeviceClassID);

        case kAudioObjectPropertyOwner:
            return WriteScalar<AudioObjectID>(outData, inDataSize, outDataSize, kObjectID_PlugIn);

        case kAudioObjectPropertyName:
            return WriteScalar<CFStringRef>(outData, inDataSize, outDataSize, CFSTR(OUTPAW_DEVICE_NAME));

        case kAudioObjectPropertyModelName:
            return WriteScalar<CFStringRef>(outData, inDataSize, outDataSize, CFSTR(OUTPAW_DEVICE_NAME));

        case kAudioObjectPropertyManufacturer:
            return WriteScalar<CFStringRef>(outData, inDataSize, outDataSize, CFSTR(OUTPAW_MANUFACTURER));

        case kAudioObjectPropertyOwnedObjects: {
            const UInt32 count = DeviceOwnedStreamCount(address, qualifierData, qualifierSize);
            const AudioObjectID ids[1] = {kObjectID_StreamInput};
            return WriteObjectList(outData, inDataSize, outDataSize, ids, count);
        }

        case kAudioDevicePropertyDeviceUID:
            return WriteScalar<CFStringRef>(outData, inDataSize, outDataSize, CFSTR(OUTPAW_DEVICE_UID));

        case kAudioDevicePropertyModelUID:
            return WriteScalar<CFStringRef>(outData, inDataSize, outDataSize, CFSTR(OUTPAW_MODEL_UID));

        case kAudioDevicePropertyTransportType:
            return WriteScalar<UInt32>(outData, inDataSize, outDataSize,
                                       static_cast<UInt32>(kAudioDeviceTransportTypeVirtual));

        case kAudioDevicePropertyRelatedDevices: {
            const AudioObjectID ids[1] = {kObjectID_Device};
            return WriteObjectList(outData, inDataSize, outDataSize, ids, 1u);
        }

        case kAudioDevicePropertyClockDomain:
            return WriteScalar<UInt32>(outData, inDataSize, outDataSize, 0u);

        case kAudioDevicePropertyDeviceIsAlive:
            return WriteScalar<UInt32>(outData, inDataSize, outDataSize, 1u);

        case kAudioDevicePropertyDeviceIsRunning:
        case kAudioDevicePropertyDeviceIsRunningSomewhere: {
            UInt32 running = 0;
            pthread_mutex_lock(&gStateMutex);
            running = (gRunningClients > 0) ? 1u : 0u;
            pthread_mutex_unlock(&gStateMutex);
            return WriteScalar<UInt32>(outData, inDataSize, outDataSize, running);
        }

        case kAudioDevicePropertyDeviceCanBeDefaultDevice:
            return WriteScalar<UInt32>(outData, inDataSize, outDataSize,
                                       ScopeAllowsInput(address->mScope) ? 1u : 0u);

        case kAudioDevicePropertyDeviceCanBeDefaultSystemDevice:
            // Input-only device: never a system output device.
            return WriteScalar<UInt32>(outData, inDataSize, outDataSize, 0u);

        case kAudioDevicePropertyLatency:
            return WriteScalar<UInt32>(outData, inDataSize, outDataSize, 0u);

        case kAudioDevicePropertySafetyOffset:
            return WriteScalar<UInt32>(outData, inDataSize, outDataSize, 0u);

        case kAudioDevicePropertyStreams: {
            const UInt32 count = DeviceInputStreamCount(address->mScope);
            const AudioObjectID ids[1] = {kObjectID_StreamInput};
            return WriteObjectList(outData, inDataSize, outDataSize, ids, count);
        }

        case kAudioObjectPropertyControlList:
            *outDataSize = 0;
            return kAudioHardwareNoError;

        case kAudioDevicePropertyNominalSampleRate:
            return WriteScalar<Float64>(outData, inDataSize, outDataSize, static_cast<Float64>(kPawaSampleRate));

        case kAudioDevicePropertyAvailableNominalSampleRates: {
            AudioValueRange range;
            range.mMinimum = static_cast<Float64>(kPawaSampleRate);
            range.mMaximum = static_cast<Float64>(kPawaSampleRate);
            return WriteScalar<AudioValueRange>(outData, inDataSize, outDataSize, range);
        }

        case kAudioDevicePropertyIsHidden:
            return WriteScalar<UInt32>(outData, inDataSize, outDataSize, 0u);

        case kAudioDevicePropertyPreferredChannelsForStereo: {
            const UInt32 channels[2] = {1u, 2u};
            if (outData == nullptr || inDataSize < sizeof(channels)) {
                return kAudioHardwareBadPropertySizeError;
            }
            std::memcpy(outData, channels, sizeof(channels));
            *outDataSize = sizeof(channels);
            return kAudioHardwareNoError;
        }

        case kAudioDevicePropertyPreferredChannelLayout: {
            if (outData == nullptr || inDataSize < kStereoChannelLayoutSize) {
                return kAudioHardwareBadPropertySizeError;
            }
            alignas(AudioChannelLayout) uint8_t storage[kStereoChannelLayoutSize] = {};
            AudioChannelLayout* layout = reinterpret_cast<AudioChannelLayout*>(storage);
            layout->mChannelLayoutTag = kAudioChannelLayoutTag_UseChannelDescriptions;
            layout->mChannelBitmap = static_cast<AudioChannelBitmap>(0);
            layout->mNumberChannelDescriptions = 2;
            layout->mChannelDescriptions[0].mChannelLabel = kAudioChannelLabel_Left;
            layout->mChannelDescriptions[1].mChannelLabel = kAudioChannelLabel_Right;
            std::memcpy(outData, storage, kStereoChannelLayoutSize);
            *outDataSize = kStereoChannelLayoutSize;
            return kAudioHardwareNoError;
        }

        case kAudioDevicePropertyZeroTimeStampPeriod:
            return WriteScalar<UInt32>(outData, inDataSize, outDataSize, kDeviceZeroTimeStampPeriod);

        case kOutpawPropertyVolume:
            return WriteScalar<Float32>(outData, inDataSize, outDataSize, LoadVolume());

        default:
            return kAudioHardwareUnknownPropertyError;
    }
}

static OSStatus DeviceIsPropertySettable(const AudioObjectPropertyAddress* address, Boolean* outIsSettable)
{
    switch (address->mSelector) {
        case kAudioDevicePropertyNominalSampleRate:
        case kOutpawPropertyVolume:
            *outIsSettable = true;
            return kAudioHardwareNoError;

        case kAudioObjectPropertyBaseClass:
        case kAudioObjectPropertyClass:
        case kAudioObjectPropertyOwner:
        case kAudioObjectPropertyName:
        case kAudioObjectPropertyModelName:
        case kAudioObjectPropertyManufacturer:
        case kAudioObjectPropertyOwnedObjects:
        case kAudioDevicePropertyDeviceUID:
        case kAudioDevicePropertyModelUID:
        case kAudioDevicePropertyTransportType:
        case kAudioDevicePropertyRelatedDevices:
        case kAudioDevicePropertyClockDomain:
        case kAudioDevicePropertyDeviceIsAlive:
        case kAudioDevicePropertyDeviceIsRunning:
        case kAudioDevicePropertyDeviceIsRunningSomewhere:
        case kAudioDevicePropertyDeviceCanBeDefaultDevice:
        case kAudioDevicePropertyDeviceCanBeDefaultSystemDevice:
        case kAudioDevicePropertyLatency:
        case kAudioDevicePropertyStreams:
        case kAudioObjectPropertyControlList:
        case kAudioDevicePropertySafetyOffset:
        case kAudioDevicePropertyAvailableNominalSampleRates:
        case kAudioDevicePropertyIsHidden:
        case kAudioDevicePropertyPreferredChannelsForStereo:
        case kAudioDevicePropertyPreferredChannelLayout:
        case kAudioDevicePropertyZeroTimeStampPeriod:
            *outIsSettable = false;
            return kAudioHardwareNoError;

        default:
            return kAudioHardwareUnknownPropertyError;
    }
}

static OSStatus DeviceSetPropertyData(const AudioObjectPropertyAddress* address,
                                      UInt32 inDataSize, const void* inData, UInt32* outNumberPropertiesChanged,
                                      AudioObjectPropertyAddress outChangedAddresses[2])
{
    *outNumberPropertiesChanged = 0;

    switch (address->mSelector) {
        case kAudioDevicePropertyNominalSampleRate: {
            if (inData == nullptr || inDataSize != sizeof(Float64)) {
                return kAudioHardwareBadPropertySizeError;
            }
            Float64 requested = 0.0;
            std::memcpy(&requested, inData, sizeof(requested));
            if (requested != static_cast<Float64>(kPawaSampleRate)) {
                // Only 48 kHz is supported by the shared-memory transport.
                return kAudioHardwareUnsupportedOperationError;
            }
            return kAudioHardwareNoError;
        }

        case kOutpawPropertyVolume: {
            if (inData == nullptr || inDataSize != sizeof(Float32)) {
                return kAudioHardwareBadPropertySizeError;
            }
            Float32 requested = 0.0f;
            std::memcpy(&requested, inData, sizeof(requested));
            if (__builtin_isnan(requested)) {
                return kAudioHardwareIllegalOperationError;
            }
            if (requested < 0.0f) {
                requested = 0.0f;
            } else if (requested > 1.0f) {
                requested = 1.0f;
            }
            StoreVolume(requested);
            *outNumberPropertiesChanged = 1;
            outChangedAddresses[0].mSelector = kOutpawPropertyVolume;
            outChangedAddresses[0].mScope    = kAudioObjectPropertyScopeGlobal;
            outChangedAddresses[0].mElement  = kElementMain;
            return kAudioHardwareNoError;
        }

        default:
            if (DeviceHasProperty(address)) {
                return kAudioHardwareUnsupportedOperationError;
            }
            return kAudioHardwareUnknownPropertyError;
    }
}

// ---------------------------------------------------------------------------
// Property helpers: AudioStream object (single input stream)
// ---------------------------------------------------------------------------

static Boolean StreamHasProperty(const AudioObjectPropertyAddress* address)
{
    switch (address->mSelector) {
        case kAudioObjectPropertyBaseClass:
        case kAudioObjectPropertyClass:
        case kAudioObjectPropertyOwner:
        case kAudioObjectPropertyOwnedObjects:
        case kAudioStreamPropertyIsActive:
        case kAudioStreamPropertyDirection:
        case kAudioStreamPropertyTerminalType:
        case kAudioStreamPropertyStartingChannel:
        case kAudioStreamPropertyLatency:
        case kAudioStreamPropertyVirtualFormat:
        case kAudioStreamPropertyPhysicalFormat:
        case kAudioStreamPropertyAvailableVirtualFormats:
        case kAudioStreamPropertyAvailablePhysicalFormats:
            return true;
        default:
            return false;
    }
}

static OSStatus StreamGetPropertyDataSize(const AudioObjectPropertyAddress* address, UInt32* outDataSize)
{
    switch (address->mSelector) {
        case kAudioObjectPropertyBaseClass:
        case kAudioObjectPropertyClass:
            *outDataSize = sizeof(AudioClassID);
            return kAudioHardwareNoError;

        case kAudioObjectPropertyOwner:
            *outDataSize = sizeof(AudioObjectID);
            return kAudioHardwareNoError;

        case kAudioObjectPropertyOwnedObjects:
            *outDataSize = 0;
            return kAudioHardwareNoError;

        case kAudioStreamPropertyIsActive:
        case kAudioStreamPropertyDirection:
        case kAudioStreamPropertyTerminalType:
        case kAudioStreamPropertyStartingChannel:
        case kAudioStreamPropertyLatency:
            *outDataSize = sizeof(UInt32);
            return kAudioHardwareNoError;

        case kAudioStreamPropertyVirtualFormat:
        case kAudioStreamPropertyPhysicalFormat:
            *outDataSize = sizeof(AudioStreamBasicDescription);
            return kAudioHardwareNoError;

        case kAudioStreamPropertyAvailableVirtualFormats:
        case kAudioStreamPropertyAvailablePhysicalFormats:
            *outDataSize = sizeof(AudioStreamRangedDescription);
            return kAudioHardwareNoError;

        default:
            return kAudioHardwareUnknownPropertyError;
    }
}

static OSStatus StreamGetPropertyData(const AudioObjectPropertyAddress* address,
                                      UInt32 inDataSize, UInt32* outDataSize, void* outData)
{
    switch (address->mSelector) {
        case kAudioObjectPropertyBaseClass:
            return WriteScalar<AudioClassID>(outData, inDataSize, outDataSize, kAudioObjectClassID);

        case kAudioObjectPropertyClass:
            return WriteScalar<AudioClassID>(outData, inDataSize, outDataSize, kAudioStreamClassID);

        case kAudioObjectPropertyOwner:
            return WriteScalar<AudioObjectID>(outData, inDataSize, outDataSize, kObjectID_Device);

        case kAudioObjectPropertyOwnedObjects:
            *outDataSize = 0;
            return kAudioHardwareNoError;

        case kAudioStreamPropertyIsActive: {
            UInt32 active = 0;
            pthread_mutex_lock(&gStateMutex);
            active = gStreamInputActive ? 1u : 0u;
            pthread_mutex_unlock(&gStateMutex);
            return WriteScalar<UInt32>(outData, inDataSize, outDataSize, active);
        }

        case kAudioStreamPropertyDirection:
            return WriteScalar<UInt32>(outData, inDataSize, outDataSize, 1u);

        case kAudioStreamPropertyTerminalType:
            return WriteScalar<UInt32>(outData, inDataSize, outDataSize,
                                       static_cast<UInt32>(kAudioStreamTerminalTypeMicrophone));

        case kAudioStreamPropertyStartingChannel:
            return WriteScalar<UInt32>(outData, inDataSize, outDataSize, 1u);

        case kAudioStreamPropertyLatency:
            return WriteScalar<UInt32>(outData, inDataSize, outDataSize, 0u);

        case kAudioStreamPropertyVirtualFormat:
        case kAudioStreamPropertyPhysicalFormat: {
            const AudioStreamBasicDescription format = MakeStreamFormat();
            return WriteScalar<AudioStreamBasicDescription>(outData, inDataSize, outDataSize, format);
        }

        case kAudioStreamPropertyAvailableVirtualFormats:
        case kAudioStreamPropertyAvailablePhysicalFormats: {
            const AudioStreamRangedDescription description = MakeRangedFormat();
            return WriteScalar<AudioStreamRangedDescription>(outData, inDataSize, outDataSize, description);
        }

        default:
            return kAudioHardwareUnknownPropertyError;
    }
}

static OSStatus StreamIsPropertySettable(const AudioObjectPropertyAddress* address, Boolean* outIsSettable)
{
    switch (address->mSelector) {
        case kAudioStreamPropertyIsActive:
        case kAudioStreamPropertyVirtualFormat:
        case kAudioStreamPropertyPhysicalFormat:
            *outIsSettable = true;
            return kAudioHardwareNoError;

        case kAudioObjectPropertyBaseClass:
        case kAudioObjectPropertyClass:
        case kAudioObjectPropertyOwner:
        case kAudioObjectPropertyOwnedObjects:
        case kAudioStreamPropertyDirection:
        case kAudioStreamPropertyTerminalType:
        case kAudioStreamPropertyStartingChannel:
        case kAudioStreamPropertyLatency:
        case kAudioStreamPropertyAvailableVirtualFormats:
        case kAudioStreamPropertyAvailablePhysicalFormats:
            *outIsSettable = false;
            return kAudioHardwareNoError;

        default:
            return kAudioHardwareUnknownPropertyError;
    }
}

static OSStatus StreamSetPropertyData(const AudioObjectPropertyAddress* address,
                                      UInt32 inDataSize, const void* inData, UInt32* outNumberPropertiesChanged,
                                      AudioObjectPropertyAddress outChangedAddresses[2])
{
    *outNumberPropertiesChanged = 0;

    switch (address->mSelector) {
        case kAudioStreamPropertyIsActive: {
            if (inData == nullptr || inDataSize != sizeof(UInt32)) {
                return kAudioHardwareBadPropertySizeError;
            }
            UInt32 requested = 0;
            std::memcpy(&requested, inData, sizeof(requested));
            const bool newActive = (requested != 0);

            bool changed = false;
            pthread_mutex_lock(&gStateMutex);
            if (gStreamInputActive != newActive) {
                gStreamInputActive = newActive;
                changed = true;
            }
            pthread_mutex_unlock(&gStateMutex);

            if (newActive) {
                RequestReadReset();
            }
            if (changed) {
                *outNumberPropertiesChanged = 1;
                outChangedAddresses[0].mSelector = kAudioStreamPropertyIsActive;
                outChangedAddresses[0].mScope    = kAudioObjectPropertyScopeGlobal;
                outChangedAddresses[0].mElement  = kElementMain;
            }
            return kAudioHardwareNoError;
        }

        case kAudioStreamPropertyVirtualFormat:
        case kAudioStreamPropertyPhysicalFormat: {
            if (inData == nullptr || inDataSize != sizeof(AudioStreamBasicDescription)) {
                return kAudioHardwareBadPropertySizeError;
            }
            AudioStreamBasicDescription requested;
            std::memcpy(&requested, inData, sizeof(requested));
            if (!FormatIsSupported(requested)) {
                return kAudioDeviceUnsupportedFormatError;
            }
            // Fixed 48 kHz stereo float32 format; matching request is a no-op.
            return kAudioHardwareNoError;
        }

        default:
            if (StreamHasProperty(address)) {
                return kAudioHardwareUnsupportedOperationError;
            }
            return kAudioHardwareUnknownPropertyError;
    }
}

// ---------------------------------------------------------------------------
// AudioServerPlugInDriverInterface implementation
// ---------------------------------------------------------------------------

static HRESULT Outpaw_QueryInterface(void* inDriver, REFIID inUUID, LPVOID* outInterface)
{
    if (inDriver != static_cast<void*>(gDriverRef)) {
        return kAudioHardwareBadObjectError;
    }
    if (outInterface == nullptr) {
        return kAudioHardwareIllegalOperationError;
    }

    CFUUIDRef requestedUUID = CFUUIDCreateFromUUIDBytes(nullptr, inUUID);
    if (requestedUUID == nullptr) {
        return kAudioHardwareIllegalOperationError;
    }

    HRESULT result = E_NOINTERFACE;
    if (CFEqual(requestedUUID, IUnknownUUID) ||
        CFEqual(requestedUUID, kAudioServerPlugInDriverInterfaceUUID)) {
        __atomic_add_fetch(&gRefCount, 1UL, __ATOMIC_RELAXED);
        *outInterface = static_cast<void*>(gDriverRef);
        result = 0;  // S_OK
    }
    CFRelease(requestedUUID);
    return result;
}

static ULONG Outpaw_AddRef(void* inDriver)
{
    if (inDriver != static_cast<void*>(gDriverRef)) {
        return 0;
    }
    return __atomic_add_fetch(&gRefCount, 1UL, __ATOMIC_RELAXED);
}

static ULONG Outpaw_Release(void* inDriver)
{
    if (inDriver != static_cast<void*>(gDriverRef)) {
        return 0;
    }
    if (__atomic_load_n(&gRefCount, __ATOMIC_RELAXED) == 0) {
        return 0;
    }
    return __atomic_sub_fetch(&gRefCount, 1UL, __ATOMIC_RELAXED);
}

static OSStatus Outpaw_Initialize(AudioServerPlugInDriverRef inDriver, AudioServerPlugInHostRef inHost)
{
    if (inDriver != gDriverRef) {
        return kAudioHardwareBadObjectError;
    }

    mach_timebase_info_data_t timebase;
    if (mach_timebase_info(&timebase) != 0 || timebase.numer == 0 || timebase.denom == 0) {
        return kAudioHardwareUnspecifiedError;
    }
    // Host ticks are nanoseconds scaled by numer/denom.
    const double hostClockFrequency =
        (static_cast<double>(timebase.denom) / static_cast<double>(timebase.numer)) * 1000000000.0;
    if (!(hostClockFrequency > 0.0)) {
        return kAudioHardwareUnspecifiedError;
    }

    pthread_mutex_lock(&gClockMutex);
    gHostTicksPerFrame    = hostClockFrequency / static_cast<double>(kPawaSampleRate);
    gClockAnchorHostTime  = mach_absolute_time();
    gClockTimestampIndex  = 0;
    pthread_mutex_unlock(&gClockMutex);

    __atomic_store_n(&gHost, inHost, __ATOMIC_RELEASE);

    pthread_mutex_lock(&gStateMutex);
    // Best-effort: if the segment cannot be created/opened (for example, a
    // host sandbox restriction), the device still registers and outputs silence.
    AttachSharedRing();
    gRunningClients = 0;
    gStreamInputActive = true;
    pthread_mutex_unlock(&gStateMutex);

    RequestReadReset();
    return kAudioHardwareNoError;
}

static OSStatus Outpaw_CreateDevice(AudioServerPlugInDriverRef inDriver, CFDictionaryRef inDescription,
                                    const AudioServerPlugInClientInfo* inClientInfo,
                                    AudioObjectID* outDeviceObjectID)
{
    (void)inDescription;
    (void)inClientInfo;
    (void)outDeviceObjectID;
    if (inDriver != gDriverRef) {
        return kAudioHardwareBadObjectError;
    }
    // Not a transport manager; the single device is published statically.
    return kAudioHardwareUnsupportedOperationError;
}

static OSStatus Outpaw_DestroyDevice(AudioServerPlugInDriverRef inDriver, AudioObjectID inDeviceObjectID)
{
    (void)inDeviceObjectID;
    if (inDriver != gDriverRef) {
        return kAudioHardwareBadObjectError;
    }
    return kAudioHardwareUnsupportedOperationError;
}

static OSStatus Outpaw_AddDeviceClient(AudioServerPlugInDriverRef inDriver, AudioObjectID inDeviceObjectID,
                                       const AudioServerPlugInClientInfo* inClientInfo)
{
    (void)inClientInfo;
    if (inDriver != gDriverRef) {
        return kAudioHardwareBadObjectError;
    }
    if (inDeviceObjectID != kObjectID_Device) {
        return kAudioHardwareBadObjectError;
    }
    return kAudioHardwareNoError;
}

static OSStatus Outpaw_RemoveDeviceClient(AudioServerPlugInDriverRef inDriver, AudioObjectID inDeviceObjectID,
                                          const AudioServerPlugInClientInfo* inClientInfo)
{
    (void)inClientInfo;
    if (inDriver != gDriverRef) {
        return kAudioHardwareBadObjectError;
    }
    if (inDeviceObjectID != kObjectID_Device) {
        return kAudioHardwareBadObjectError;
    }
    return kAudioHardwareNoError;
}

static OSStatus Outpaw_PerformDeviceConfigurationChange(AudioServerPlugInDriverRef inDriver,
                                                        AudioObjectID inDeviceObjectID,
                                                        UInt64 inChangeAction, void* inChangeInfo)
{
    (void)inChangeAction;
    (void)inChangeInfo;
    if (inDriver != gDriverRef) {
        return kAudioHardwareBadObjectError;
    }
    if (inDeviceObjectID != kObjectID_Device) {
        return kAudioHardwareBadObjectError;
    }
    // No asynchronous configuration changes are requested by this plug-in.
    return kAudioHardwareNoError;
}

static OSStatus Outpaw_AbortDeviceConfigurationChange(AudioServerPlugInDriverRef inDriver,
                                                      AudioObjectID inDeviceObjectID,
                                                      UInt64 inChangeAction, void* inChangeInfo)
{
    (void)inChangeAction;
    (void)inChangeInfo;
    if (inDriver != gDriverRef) {
        return kAudioHardwareBadObjectError;
    }
    if (inDeviceObjectID != kObjectID_Device) {
        return kAudioHardwareBadObjectError;
    }
    return kAudioHardwareNoError;
}

static Boolean Outpaw_HasProperty(AudioServerPlugInDriverRef inDriver, AudioObjectID inObjectID,
                                  pid_t inClientProcessID, const AudioObjectPropertyAddress* inAddress)
{
    (void)inClientProcessID;
    if (inDriver != gDriverRef || inAddress == nullptr) {
        return false;
    }
    switch (inObjectID) {
        case kObjectID_PlugIn:
            return PlugInHasProperty(inAddress);
        case kObjectID_Device:
            return DeviceHasProperty(inAddress);
        case kObjectID_StreamInput:
            return StreamHasProperty(inAddress);
        default:
            return false;
    }
}

static OSStatus Outpaw_IsPropertySettable(AudioServerPlugInDriverRef inDriver, AudioObjectID inObjectID,
                                          pid_t inClientProcessID, const AudioObjectPropertyAddress* inAddress,
                                          Boolean* outIsSettable)
{
    (void)inClientProcessID;
    if (inDriver != gDriverRef) {
        return kAudioHardwareBadObjectError;
    }
    if (inAddress == nullptr || outIsSettable == nullptr) {
        return kAudioHardwareIllegalOperationError;
    }
    switch (inObjectID) {
        case kObjectID_PlugIn:
            if (!PlugInHasProperty(inAddress)) {
                return kAudioHardwareUnknownPropertyError;
            }
            *outIsSettable = false;
            return kAudioHardwareNoError;
        case kObjectID_Device:
            return DeviceIsPropertySettable(inAddress, outIsSettable);
        case kObjectID_StreamInput:
            return StreamIsPropertySettable(inAddress, outIsSettable);
        default:
            return kAudioHardwareBadObjectError;
    }
}

static OSStatus Outpaw_GetPropertyDataSize(AudioServerPlugInDriverRef inDriver, AudioObjectID inObjectID,
                                           pid_t inClientProcessID,
                                           const AudioObjectPropertyAddress* inAddress,
                                           UInt32 inQualifierDataSize, const void* inQualifierData,
                                           UInt32* outDataSize)
{
    (void)inClientProcessID;
    if (inDriver != gDriverRef) {
        return kAudioHardwareBadObjectError;
    }
    if (inAddress == nullptr || outDataSize == nullptr) {
        return kAudioHardwareIllegalOperationError;
    }
    switch (inObjectID) {
        case kObjectID_PlugIn:
            return PlugInGetPropertyDataSize(inAddress, inQualifierDataSize, inQualifierData, outDataSize);
        case kObjectID_Device:
            return DeviceGetPropertyDataSize(inAddress, inQualifierDataSize, inQualifierData, outDataSize);
        case kObjectID_StreamInput:
            return StreamGetPropertyDataSize(inAddress, outDataSize);
        default:
            return kAudioHardwareBadObjectError;
    }
}

static OSStatus Outpaw_GetPropertyData(AudioServerPlugInDriverRef inDriver, AudioObjectID inObjectID,
                                       pid_t inClientProcessID,
                                       const AudioObjectPropertyAddress* inAddress,
                                       UInt32 inQualifierDataSize, const void* inQualifierData,
                                       UInt32 inDataSize, UInt32* outDataSize, void* outData)
{
    (void)inClientProcessID;
    if (inDriver != gDriverRef) {
        return kAudioHardwareBadObjectError;
    }
    if (inAddress == nullptr || outDataSize == nullptr || outData == nullptr) {
        return kAudioHardwareIllegalOperationError;
    }
    switch (inObjectID) {
        case kObjectID_PlugIn:
            return PlugInGetPropertyData(inAddress, inQualifierDataSize, inQualifierData,
                                         inDataSize, outDataSize, outData);
        case kObjectID_Device:
            return DeviceGetPropertyData(inAddress, inQualifierDataSize, inQualifierData,
                                         inDataSize, outDataSize, outData);
        case kObjectID_StreamInput:
            return StreamGetPropertyData(inAddress, inDataSize, outDataSize, outData);
        default:
            return kAudioHardwareBadObjectError;
    }
}

static OSStatus Outpaw_SetPropertyData(AudioServerPlugInDriverRef inDriver, AudioObjectID inObjectID,
                                       pid_t inClientProcessID,
                                       const AudioObjectPropertyAddress* inAddress,
                                       UInt32 inQualifierDataSize, const void* inQualifierData,
                                       UInt32 inDataSize, const void* inData)
{
    (void)inClientProcessID;
    (void)inQualifierDataSize;
    (void)inQualifierData;
    if (inDriver != gDriverRef) {
        return kAudioHardwareBadObjectError;
    }
    if (inAddress == nullptr) {
        return kAudioHardwareIllegalOperationError;
    }

    UInt32 changedCount = 0;
    AudioObjectPropertyAddress changedAddresses[2];
    OSStatus result = kAudioHardwareNoError;

    switch (inObjectID) {
        case kObjectID_PlugIn:
            // No settable plug-in properties.
            result = PlugInHasProperty(inAddress) ? kAudioHardwareUnsupportedOperationError
                                                  : kAudioHardwareUnknownPropertyError;
            break;
        case kObjectID_Device:
            result = DeviceSetPropertyData(inAddress, inDataSize, inData, &changedCount, changedAddresses);
            break;
        case kObjectID_StreamInput:
            result = StreamSetPropertyData(inAddress, inDataSize, inData, &changedCount, changedAddresses);
            break;
        default:
            return kAudioHardwareBadObjectError;
    }

    if (result == kAudioHardwareNoError && changedCount > 0) {
        for (UInt32 i = 0; i < changedCount && i < 2u; ++i) {
            NotifyPropertiesChanged(inObjectID, changedAddresses[i].mSelector,
                                    changedAddresses[i].mScope, changedAddresses[i].mElement);
        }
    }
    return result;
}

static OSStatus Outpaw_StartIO(AudioServerPlugInDriverRef inDriver, AudioObjectID inDeviceObjectID,
                               UInt32 inClientID)
{
    (void)inClientID;
    if (inDriver != gDriverRef) {
        return kAudioHardwareBadObjectError;
    }
    if (inDeviceObjectID != kObjectID_Device) {
        return kAudioHardwareBadObjectError;
    }

    pthread_mutex_lock(&gStateMutex);
    if (gRunningClients == UINT32_MAX) {
        pthread_mutex_unlock(&gStateMutex);
        return kAudioHardwareIllegalOperationError;
    }
    if (gRunningClients == 0) {
        // Late attach: if the shared-memory segment was unavailable at load
        // time (or was removed), try again now.
        AttachSharedRing();

        pthread_mutex_lock(&gClockMutex);
        gClockAnchorHostTime = mach_absolute_time();
        gClockTimestampIndex = 0;
        pthread_mutex_unlock(&gClockMutex);

        RequestReadReset();
    }
    ++gRunningClients;
    pthread_mutex_unlock(&gStateMutex);
    return kAudioHardwareNoError;
}

static OSStatus Outpaw_StopIO(AudioServerPlugInDriverRef inDriver, AudioObjectID inDeviceObjectID,
                              UInt32 inClientID)
{
    (void)inClientID;
    if (inDriver != gDriverRef) {
        return kAudioHardwareBadObjectError;
    }
    if (inDeviceObjectID != kObjectID_Device) {
        return kAudioHardwareBadObjectError;
    }

    pthread_mutex_lock(&gStateMutex);
    if (gRunningClients == 0) {
        pthread_mutex_unlock(&gStateMutex);
        return kAudioHardwareIllegalOperationError;
    }
    --gRunningClients;
    pthread_mutex_unlock(&gStateMutex);
    return kAudioHardwareNoError;
}

static OSStatus Outpaw_GetZeroTimeStamp(AudioServerPlugInDriverRef inDriver, AudioObjectID inDeviceObjectID,
                                        UInt32 inClientID, Float64* outSampleTime, UInt64* outHostTime,
                                        UInt64* outSeed)
{
    (void)inClientID;
    if (inDriver != gDriverRef) {
        return kAudioHardwareBadObjectError;
    }
    if (inDeviceObjectID != kObjectID_Device) {
        return kAudioHardwareBadObjectError;
    }
    if (outSampleTime == nullptr || outHostTime == nullptr || outSeed == nullptr) {
        return kAudioHardwareIllegalOperationError;
    }

    pthread_mutex_lock(&gClockMutex);
    const uint64_t now = mach_absolute_time();
    const double ticksPerPeriod = gHostTicksPerFrame * static_cast<double>(kDeviceZeroTimeStampPeriod);
    const uint64_t nextHostTime =
        gClockAnchorHostTime + static_cast<uint64_t>(static_cast<double>(gClockTimestampIndex + 1) * ticksPerPeriod);
    if (nextHostTime <= now) {
        ++gClockTimestampIndex;
    }
    *outSampleTime = static_cast<Float64>(gClockTimestampIndex) * static_cast<Float64>(kDeviceZeroTimeStampPeriod);
    *outHostTime   = gClockAnchorHostTime +
                     static_cast<uint64_t>(static_cast<Float64>(gClockTimestampIndex) * ticksPerPeriod);
    *outSeed       = 1;
    pthread_mutex_unlock(&gClockMutex);
    return kAudioHardwareNoError;
}

static OSStatus Outpaw_WillDoIOOperation(AudioServerPlugInDriverRef inDriver, AudioObjectID inDeviceObjectID,
                                         UInt32 inClientID, UInt32 inOperationID, Boolean* outWillDo,
                                         Boolean* outWillDoInPlace)
{
    (void)inClientID;
    if (inDriver != gDriverRef) {
        return kAudioHardwareBadObjectError;
    }
    if (inDeviceObjectID != kObjectID_Device) {
        return kAudioHardwareBadObjectError;
    }

    Boolean willDo = false;
    Boolean willDoInPlace = true;
    if (inOperationID == kAudioServerPlugInIOOperationReadInput) {
        willDo = true;
        willDoInPlace = true;
    }
    if (outWillDo != nullptr) {
        *outWillDo = willDo;
    }
    if (outWillDoInPlace != nullptr) {
        *outWillDoInPlace = willDoInPlace;
    }
    return kAudioHardwareNoError;
}

static OSStatus Outpaw_BeginIOOperation(AudioServerPlugInDriverRef inDriver, AudioObjectID inDeviceObjectID,
                                        UInt32 inClientID, UInt32 inOperationID, UInt32 inIOBufferFrameSize,
                                        const AudioServerPlugInIOCycleInfo* inIOCycleInfo)
{
    (void)inClientID;
    (void)inOperationID;
    (void)inIOBufferFrameSize;
    (void)inIOCycleInfo;
    if (inDriver != gDriverRef) {
        return kAudioHardwareBadObjectError;
    }
    if (inDeviceObjectID != kObjectID_Device) {
        return kAudioHardwareBadObjectError;
    }
    return kAudioHardwareNoError;
}

static OSStatus Outpaw_DoIOOperation(AudioServerPlugInDriverRef inDriver, AudioObjectID inDeviceObjectID,
                                     AudioObjectID inStreamObjectID, UInt32 inClientID, UInt32 inOperationID,
                                     UInt32 inIOBufferFrameSize, const AudioServerPlugInIOCycleInfo* inIOCycleInfo,
                                     void* ioMainBuffer, void* ioSecondaryBuffer)
{
    (void)inClientID;
    (void)inIOCycleInfo;
    (void)ioSecondaryBuffer;
    if (inDriver != gDriverRef) {
        return kAudioHardwareBadObjectError;
    }
    if (inDeviceObjectID != kObjectID_Device) {
        return kAudioHardwareBadObjectError;
    }
    if (inStreamObjectID != kObjectID_StreamInput) {
        return kAudioHardwareBadObjectError;
    }
    if (inOperationID != kAudioServerPlugInIOOperationReadInput) {
        // Only ReadInput is advertised by WillDoIOOperation; ignore anything else.
        return kAudioHardwareNoError;
    }
    if (inIOBufferFrameSize == 0) {
        return kAudioHardwareNoError;
    }
    if (ioMainBuffer == nullptr) {
        return kAudioHardwareIllegalOperationError;
    }
    // Sanity bound against a bogus frame count (real HAL IO buffers are far smaller).
    if (inIOBufferFrameSize > 0x100000u) {
        return kAudioHardwareIllegalOperationError;
    }

    RenderInputAudio(static_cast<float*>(ioMainBuffer), inIOBufferFrameSize);
    return kAudioHardwareNoError;
}

static OSStatus Outpaw_EndIOOperation(AudioServerPlugInDriverRef inDriver, AudioObjectID inDeviceObjectID,
                                      UInt32 inClientID, UInt32 inOperationID, UInt32 inIOBufferFrameSize,
                                      const AudioServerPlugInIOCycleInfo* inIOCycleInfo)
{
    (void)inClientID;
    (void)inOperationID;
    (void)inIOBufferFrameSize;
    (void)inIOCycleInfo;
    if (inDriver != gDriverRef) {
        return kAudioHardwareBadObjectError;
    }
    if (inDeviceObjectID != kObjectID_Device) {
        return kAudioHardwareBadObjectError;
    }
    return kAudioHardwareNoError;
}

}  // namespace

// ---------------------------------------------------------------------------
// Driver vtable and CFPlugIn factory
// ---------------------------------------------------------------------------

// The vtable must follow the exact member order of
// AudioServerPlugInDriverInterface in <CoreAudio/AudioServerPlugIn.h>.
static AudioServerPlugInDriverInterface gDriverInterface = {
    nullptr,                              // _reserved
    Outpaw_QueryInterface,                // QueryInterface
    Outpaw_AddRef,                        // AddRef
    Outpaw_Release,                       // Release
    Outpaw_Initialize,                    // Initialize
    Outpaw_CreateDevice,                  // CreateDevice
    Outpaw_DestroyDevice,                 // DestroyDevice
    Outpaw_AddDeviceClient,               // AddDeviceClient
    Outpaw_RemoveDeviceClient,            // RemoveDeviceClient
    Outpaw_PerformDeviceConfigurationChange,  // PerformDeviceConfigurationChange
    Outpaw_AbortDeviceConfigurationChange,    // AbortDeviceConfigurationChange
    Outpaw_HasProperty,                   // HasProperty
    Outpaw_IsPropertySettable,            // IsPropertySettable
    Outpaw_GetPropertyDataSize,           // GetPropertyDataSize
    Outpaw_GetPropertyData,               // GetPropertyData
    Outpaw_SetPropertyData,               // SetPropertyData
    Outpaw_StartIO,                       // StartIO
    Outpaw_StopIO,                        // StopIO
    Outpaw_GetZeroTimeStamp,              // GetZeroTimeStamp
    Outpaw_WillDoIOOperation,             // WillDoIOOperation
    Outpaw_BeginIOOperation,              // BeginIOOperation
    Outpaw_DoIOOperation,                 // DoIOOperation
    Outpaw_EndIOOperation                 // EndIOOperation
};

// CFPlugIn factory referenced by Info.plist (CFPlugInFactories).
extern "C" __attribute__((visibility("default")))
void* OutpawMic_Create(CFAllocatorRef inAllocator, CFUUIDRef inRequestedTypeUUID)
{
    (void)inAllocator;
    if (inRequestedTypeUUID == nullptr) {
        return nullptr;
    }
    if (!CFEqual(inRequestedTypeUUID, kAudioServerPlugInTypeUUID)) {
        return nullptr;
    }
    return static_cast<void*>(gDriverRef);
}

// Bind the globals used by the driver functions to the single static vtable
// instance. C++ static initialization in this translation unit runs in
// definition order, so gDriverInterface is fully initialized before this
// binder runs, and both complete before CFPlugIn can call the factory.
namespace {
struct DriverGlobalsBinder {
    DriverGlobalsBinder()
    {
        gInterfacePtr = &gDriverInterface;
        gDriverRef    = &gInterfacePtr;
    }
};
const DriverGlobalsBinder gDriverGlobalsBinder;
}  // namespace
