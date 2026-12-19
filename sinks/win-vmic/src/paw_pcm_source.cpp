#include "paw_pcm_source.h"

namespace {

// Fixed kernel paths. The kernel never reads PHONE_AS_WEBCAM_AUDIO_SHM_DIR
// (environment variables are a per-process, user-mode concept); the driver
// always uses the ProgramData directory created by install.ps1.
constexpr WCHAR kPointerPath[] =
    L"\\??\\C:\\ProgramData\\phone-as-webcam\\audio\\phone_as_webcam_pcm_v1.current";
constexpr WCHAR kDirPrefix[] = L"\\??\\C:\\ProgramData\\phone-as-webcam\\audio\\";
constexpr size_t kDirPrefixChars = (sizeof(kDirPrefix) / sizeof(WCHAR)) - 1;
constexpr size_t kPointerFileMaxBytes = 256;

static_assert(paw_audio::kShmNameLength <= 96, "pcm name fits validation bound");

uint64_t PawNowMs() {
    // KeQueryInterruptTime: 100 ns units, monotonic since boot, safe at any IRQL.
    return static_cast<uint64_t>(KeQueryInterruptTime() / 10000ull);
}

// Builds "\??\C:\ProgramData\phone-as-webcam\audio\<validated ascii name>".
// The caller must already have validated `name` with ValidateBackingName, which
// excludes separators, dots-only segments and every non-ASCII byte.
bool BuildBackingPath(const char* name, size_t length, WCHAR* out, size_t outChars,
                      UNICODE_STRING* outString) {
    if (name == nullptr || length == 0 || out == nullptr || outString == nullptr) {
        return false;
    }
    const size_t needed = kDirPrefixChars + length;
    if (needed + 1 > outChars || needed * sizeof(WCHAR) > 0xFFF0u) {
        return false;
    }
    for (size_t i = 0; i < kDirPrefixChars; ++i) {
        out[i] = kDirPrefix[i];
    }
    for (size_t i = 0; i < length; ++i) {
        out[kDirPrefixChars + i] = static_cast<WCHAR>(static_cast<unsigned char>(name[i]));
    }
    out[needed] = L'\0';
    outString->Buffer = out;
    outString->Length = static_cast<USHORT>(needed * sizeof(WCHAR));
    outString->MaximumLength = static_cast<USHORT>((needed + 1) * sizeof(WCHAR));
    return true;
}

bool SameName(const char* a, size_t aLen, const char* b, size_t bLen) {
    if (aLen != bLen) {
        return false;
    }
    for (size_t i = 0; i < aLen; ++i) {
        if (a[i] != b[i]) {
            return false;
        }
    }
    return true;
}

// Opens a read-only synchronous file without following reparse points.
// Returns nullptr on any failure (missing file, reparse point, directory).
// TODO(WDK): confirm FILE_OPEN_REPARSE_POINT and FileBasicInformation
// attribute checks against the installed WDK headers.
HANDLE OpenReadOnlyNoReparse(PCUNICODE_STRING path, NTSTATUS* outError) {
    if (outError != nullptr) {
        *outError = STATUS_SUCCESS;
    }
    OBJECT_ATTRIBUTES attributes;
    InitializeObjectAttributes(&attributes, path, OBJ_CASE_INSENSITIVE | OBJ_KERNEL_HANDLE, nullptr,
                               nullptr);
    HANDLE file = nullptr;
    IO_STATUS_BLOCK iosb{};
    // FILE_READ_ATTRIBUTES is required for the FileBasicInformation query below.
    NTSTATUS status = ZwCreateFile(&file, FILE_READ_DATA | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
                                   &attributes, &iosb, nullptr, FILE_ATTRIBUTE_NORMAL,
                                   FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                                   FILE_OPEN,
                                   FILE_NON_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT |
                                       FILE_OPEN_REPARSE_POINT,
                                   nullptr, 0);
    if (!NT_SUCCESS(status)) {
        if (outError != nullptr) {
            *outError = status;
        }
        return nullptr;
    }

    FILE_BASIC_INFORMATION basic{};
    status = ZwQueryInformationFile(file, &iosb, &basic, sizeof(basic), FileBasicInformation);
    if (!NT_SUCCESS(status) || (basic.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0) {
        ZwClose(file);
        if (outError != nullptr) {
            *outError = NT_SUCCESS(status) ? STATUS_REPARSE_POINT_ENCOUNTERED : status;
        }
        return nullptr;
    }
    return file;
}

// Attaches to the System process so that ZwMapViewOfSection / mapped-view
// access / ZwUnmapViewOfSection always use the same address space regardless of
// which thread context entered the driver. PASSIVE_LEVEL only.
//
// TODO(WDK): validate PsInitialSystemProcess + KeStackAttachProcess usage on a
// WDK machine (documented kernel APIs; PASSIVE_LEVEL required). The stream
// worker is a system thread, so this mostly hardens the teardown paths.
class SystemProcessAttachment {
public:
    SystemProcessAttachment() { KeStackAttachProcess(PsInitialSystemProcess, &apcState_); }
    ~SystemProcessAttachment() { KeUnstackDetachProcess(&apcState_); }

    SystemProcessAttachment(const SystemProcessAttachment&) = delete;
    SystemProcessAttachment& operator=(const SystemProcessAttachment&) = delete;

private:
    KAPC_STATE apcState_{};
};

}  // namespace

PawPcmSource::~PawPcmSource() { CloseBacking(); }

void PawPcmSource::Reset() {
    CloseBacking();
    nextPollMs_ = 0;
}

void PawPcmSource::CloseBackingRaw() {
    if (view_ != nullptr) {
        ZwUnmapViewOfSection(NtCurrentProcess(), view_);
        view_ = nullptr;
    }
    if (section_ != nullptr) {
        ZwClose(section_);
        section_ = nullptr;
    }
    if (file_ != nullptr) {
        ZwClose(file_);
        file_ = nullptr;
    }
    viewSize_ = 0;
    backingLength_ = 0;
    backingName_[0] = '\0';
    paw_audio::RingUnbind(&cursor_);
}

void PawPcmSource::CloseBacking() {
    if (view_ == nullptr && section_ == nullptr && file_ == nullptr) {
        viewSize_ = 0;
        backingLength_ = 0;
        backingName_[0] = '\0';
        paw_audio::RingUnbind(&cursor_);
        return;
    }
    SystemProcessAttachment attachment;
    CloseBackingRaw();
}

bool PawPcmSource::ReadPointerName(char* outName, size_t outCapacity, size_t* outLength) {
    if (outName == nullptr || outLength == nullptr || outCapacity == 0) {
        return false;
    }

    UNICODE_STRING pointerPath;
    RtlInitUnicodeString(&pointerPath, kPointerPath);
    HANDLE file = OpenReadOnlyNoReparse(&pointerPath, nullptr);
    if (file == nullptr) {
        return false;
    }

    IO_STATUS_BLOCK iosb{};
    FILE_STANDARD_INFORMATION standard{};
    NTSTATUS status =
        ZwQueryInformationFile(file, &iosb, &standard, sizeof(standard), FileStandardInformation);
    if (!NT_SUCCESS(status)) {
        ZwClose(file);
        return false;
    }
    const ULONGLONG declaredSize = static_cast<ULONGLONG>(standard.EndOfFile.QuadPart);
    if (declaredSize == 0 || declaredSize > kPointerFileMaxBytes - 1) {
        ZwClose(file);
        return false;
    }

    // Fixed stack buffer; zero-initialised so parsing is deterministic.
    char raw[kPointerFileMaxBytes] = {};
    const ULONG toRead = static_cast<ULONG>(declaredSize);
    status = ZwReadFile(file, nullptr, nullptr, nullptr, &iosb, raw, toRead, nullptr, nullptr);
    ZwClose(file);
    if (!NT_SUCCESS(status)) {
        return false;
    }
    const size_t bytesRead = static_cast<size_t>(iosb.Information);
    if (bytesRead == 0 || bytesRead > kPointerFileMaxBytes - 1) {
        return false;
    }

    // Contract: ASCII backing name followed by LF (optionally CRLF). Require
    // the newline, reject bare CR, embedded control bytes, non-ASCII and NUL.
    size_t end = 0;
    bool terminated = false;
    for (size_t i = 0; i < bytesRead; ++i) {
        const unsigned char ch = static_cast<unsigned char>(raw[i]);
        if (ch == '\n') {
            end = i;
            terminated = true;
            break;
        }
        if (ch == '\r') {
            if (i + 1 < bytesRead && raw[i + 1] == '\n') {
                end = i;
                terminated = true;
            }
            break;
        }
        if (ch < 0x20 || ch >= 0x7F) {
            return false;
        }
        ++end;
    }
    if (!terminated || end == 0 || end > outCapacity) {
        return false;
    }
    for (size_t i = 0; i < end; ++i) {
        outName[i] = raw[i];
    }
    *outLength = end;
    return true;
}

bool PawPcmSource::TryAttach(const char* backingName, size_t backingLength, uint64_t nowMs) {
    WCHAR pathBuffer[kDirPrefixChars + 128 + 1] = {};
    UNICODE_STRING backingPath;
    if (!BuildBackingPath(backingName, backingLength, pathBuffer,
                          sizeof(pathBuffer) / sizeof(pathBuffer[0]), &backingPath)) {
        return false;
    }

    HANDLE file = OpenReadOnlyNoReparse(&backingPath, nullptr);
    if (file == nullptr) {
        return false;
    }

    // Bound the mapping before creating a section: reject empty, absurdly
    // large or truncated files. Exact capacity checks happen in ValidateHeader.
    IO_STATUS_BLOCK iosb{};
    FILE_STANDARD_INFORMATION standard{};
    NTSTATUS status =
        ZwQueryInformationFile(file, &iosb, &standard, sizeof(standard), FileStandardInformation);
    if (!NT_SUCCESS(status)) {
        ZwClose(file);
        return false;
    }
    const ULONGLONG fileSize = static_cast<ULONGLONG>(standard.EndOfFile.QuadPart);
    if (fileSize < paw_audio::kHeaderSize || fileSize > paw_audio::kMaxBackingFileBytes) {
        ZwClose(file);
        return false;
    }

    // TODO(WDK): validate section creation/mapping attributes (SECTION_MAP_READ,
    // PAGE_READONLY, SEC_COMMIT) and the System-process attachment pattern for
    // a read-only file-backed section in the target WDK. If this is not valid,
    // isolate the replacement here (e.g. ZwReadFile into a bounded buffer).
    HANDLE section = nullptr;
    OBJECT_ATTRIBUTES sectionAttributes;
    InitializeObjectAttributes(&sectionAttributes, nullptr, OBJ_KERNEL_HANDLE, nullptr, nullptr);
    // Cap the section at the size we just validated so a hostile writer cannot
    // grow the file between the query and the mapping (TOCTOU).
    LARGE_INTEGER maximumSize;
    maximumSize.QuadPart = static_cast<LONGLONG>(fileSize);
    status = ZwCreateSection(&section, SECTION_MAP_READ, &sectionAttributes, &maximumSize,
                             PAGE_READONLY, SEC_COMMIT, file);
    if (!NT_SUCCESS(status)) {
        ZwClose(file);
        return false;
    }

    PVOID base = nullptr;
    SIZE_T viewSize = 0;
    status = ZwMapViewOfSection(section, NtCurrentProcess(), &base, 0, 0, nullptr, &viewSize,
                                ViewUnmap, 0, PAGE_READONLY);
    // A file-backed section is rounded up to a page boundary; anything beyond
    // the validated cap plus one page is rejected defensively.
    if (!NT_SUCCESS(status) || base == nullptr || viewSize < paw_audio::kHeaderSize ||
        viewSize > static_cast<SIZE_T>(paw_audio::kMaxBackingFileBytes + 4096u)) {
        if (NT_SUCCESS(status) && base != nullptr) {
            ZwUnmapViewOfSection(NtCurrentProcess(), base);
        }
        ZwClose(section);
        ZwClose(file);
        return false;
    }

    const auto* view = static_cast<const volatile uint8_t*>(base);
    // Validate against the real file size, not the page-rounded section view,
    // so a truncated file cannot rely on zero-filled page slack.
    const SIZE_T validatedSize =
        (viewSize < static_cast<SIZE_T>(fileSize)) ? viewSize : static_cast<SIZE_T>(fileSize);
    paw_audio::HeaderInfo info{};
    bool headerOk = false;
    __try {
        headerOk = paw_audio::ValidateHeader(view, validatedSize, &info);
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        headerOk = false;
    }
    if (!headerOk) {
        ZwUnmapViewOfSection(NtCurrentProcess(), base);
        ZwClose(section);
        ZwClose(file);
        return false;
    }

    file_ = file;
    section_ = section;
    view_ = base;
    viewSize_ = viewSize;
    backingLength_ = backingLength;
    for (size_t i = 0; i < backingLength; ++i) {
        backingName_[i] = backingName[i];
    }
    backingName_[backingLength] = '\0';
    // Start at the current write position: no replay of old audio.
    paw_audio::RingBind(&cursor_, info.ring_capacity_frames, info.write_frame, nowMs);
    return true;
}

void PawPcmSource::Refresh(uint64_t nowMs) {
    char candidate[128] = {};
    size_t candidateLength = 0;
    if (!ReadPointerName(candidate, sizeof(candidate), &candidateLength) ||
        !paw_audio::ValidateBackingName(candidate, candidateLength)) {
        CloseBackingRaw();
        return;
    }
    if (view_ != nullptr && SameName(backingName_, backingLength_, candidate, candidateLength)) {
        return;
    }
    CloseBackingRaw();
    TryAttach(candidate, candidateLength, nowMs);
}

void PawPcmSource::ReadFramesGuarded(int16_t* dst, uint32_t frames) {
    const uint64_t now = PawNowMs();
    if (now >= nextPollMs_) {
        nextPollMs_ = now + paw_audio::kPointerPollIntervalMs;
        Refresh(now);
    }
    if (view_ == nullptr) {
        paw_audio::FillSilence(dst, frames);
        return;
    }

    paw_audio::HeaderInfo info{};
    const auto* view = static_cast<const volatile uint8_t*>(view_);
    if (!paw_audio::ValidateHeader(view, viewSize_, &info)) {
        // Backing file contents no longer trustworthy: detach and retry later.
        CloseBackingRaw();
        nextPollMs_ = now + paw_audio::kPointerPollIntervalMs;
        paw_audio::FillSilence(dst, frames);
        return;
    }
    if (info.state != paw_audio::kStateActive) {
        paw_audio::FillSilence(dst, frames);
        return;
    }
    // Capacity is fixed for a backing file; re-bind defensively if the cursor
    // is missing or its capacity no longer matches the validated header.
    if (!cursor_.bound || cursor_.capacity_frames != info.ring_capacity_frames) {
        paw_audio::RingBind(&cursor_, info.ring_capacity_frames, info.write_frame, now);
    }
    paw_audio::RingRead(&cursor_, view, info.write_frame, now, dst, frames);
}

void PawPcmSource::ReadFrames(int16_t* dst, uint32_t frames) {
    if (dst == nullptr || frames == 0) {
        return;
    }
    // Hard bound: never write more than one full ring per call.
    if (frames > paw_audio::kMaxRingCapacityFrames) {
        paw_audio::FillSilence(dst, frames);
        return;
    }

    // All SHM access happens in the System process address space, and mapped
    // reads are guarded: a truncated backing file raises STATUS_IN_PAGE_ERROR
    // inside __try, never a bugcheck. The single attachment spans the guarded
    // region so an exception cannot skip the detach.
    KAPC_STATE apcState{};
    KeStackAttachProcess(PsInitialSystemProcess, &apcState);
    __try {
        ReadFramesGuarded(dst, frames);
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        CloseBackingRaw();
        nextPollMs_ = PawNowMs() + paw_audio::kPointerPollIntervalMs;
        paw_audio::FillSilence(dst, frames);
    }
    KeUnstackDetachProcess(&apcState);
}
