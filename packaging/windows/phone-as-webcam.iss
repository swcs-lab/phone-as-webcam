; Inno Setup script for phone-as-webcam (Windows x64).
;
; Build through packaging/windows/build-installer.ps1. The script supplies:
;   AppVersion, SourceExe, VendorInstaller, VendorInstallerName,
;   RenameScript, NoticeFile, OutputDir
; and pins/verifies the official unmodified VB-CABLE installer.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef SourceExe
  #define SourceExe "..\..\dist\phone-as-webcam-ui.exe"
#endif
#ifndef VendorInstaller
  #define VendorInstaller "..\..\vendor\VBCABLE_Setup_x64.exe"
#endif
#ifndef VendorInstallerName
  #define VendorInstallerName "VBCABLE_Setup_x64.exe"
#endif
#ifndef RenameScript
  #define RenameScript "rename-vbcable-endpoints.ps1"
#endif
#ifndef NoticeFile
  #define NoticeFile "VB-CABLE-NOTICE.txt"
#endif
#ifndef OutputDir
  #define OutputDir "..\..\dist"
#endif

#define AppName "phone-as-webcam"
#define AppPublisher "phone-as-webcam"
#define AppExeName "phone-as-webcam-ui.exe"

[Setup]
AppId={{7B3F4E5B-8D2C-4A7E-9F5D-2C6A9B1E4F70}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher={#AppPublisher}
DefaultDirName={autopf}\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.19041
OutputDir={#OutputDir}
OutputBaseFilename={#AppName}-setup-{#AppVersion}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
InfoBeforeFile={#NoticeFile}
UninstallDisplayName={#AppName} {#AppVersion}
UninstallDisplayIcon={app}\{#AppExeName}

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "vbcable"; Description: "Install official VB-CABLE virtual audio driver (third-party, unmodified package; may ask you to reboot)"; GroupDescription: "Microphone support (optional, requires Administrator):"; Flags: unchecked
Name: "renameendpoints"; Description: "Rename standard VB-CABLE endpoints to ""phone as webcam microphone"" and ""phone as webcam playback"" (changes existing OBS/Discord/VoiceMeeter endpoint names; requires Administrator)"; GroupDescription: "Microphone support (optional, requires Administrator):"; Flags: unchecked

[Files]
Source: "{#SourceExe}"; DestDir: "{app}"; DestName: "{#AppExeName}"; Flags: ignoreversion
Source: "{#RenameScript}"; DestDir: "{app}\tools"; Flags: ignoreversion
Source: "{#NoticeFile}"; DestDir: "{app}"; Flags: ignoreversion
Source: "run-endpoint-setup.cmd"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#VendorInstaller}"; DestDir: "{tmp}\vbcable"; DestName: "{#VendorInstallerName}"; Flags: deleteafterinstall; Tasks: vbcable

[Icons]
Name: "{group}\{#AppName}"; Filename: "{app}\{#AppExeName}"
Name: "{group}\P.A.W. Microphone setup (name VB-CABLE endpoints)"; Filename: "{app}\run-endpoint-setup.cmd"; WorkingDir: "{app}"
Name: "{group}\VB-CABLE third-party notice"; Filename: "{app}\VB-CABLE-NOTICE.txt"

[Run]
Filename: "{tmp}\vbcable\{#VendorInstallerName}"; StatusMsg: "Running the official VB-CABLE installer..."; Flags: waituntilterminated; Tasks: vbcable
Filename: "{sys}\WindowsPowerShell\v1.0\powershell.exe"; Parameters: "-NoProfile -ExecutionPolicy Bypass -File ""{app}\tools\rename-vbcable-endpoints.ps1"" -RestartAudioService -Elevate"; StatusMsg: "Naming the P.A.W. microphone endpoints..."; Flags: waituntilterminated runhidden; Tasks: renameendpoints

[UninstallRun]
Filename: "{sys}\WindowsPowerShell\v1.0\powershell.exe"; Parameters: "-NoProfile -ExecutionPolicy Bypass -File ""{app}\tools\rename-vbcable-endpoints.ps1"" -Restore -Elevate"; RunOnceId: "PawRestoreVbCableEndpointNames"; Flags: waituntilterminated runhidden

[Code]
function NextButtonClick(CurPageID: Integer): Boolean;
begin
  Result := True;
  if (CurPageID = wpSelectTasks) and WizardIsTaskSelected('renameendpoints') then
  begin
    if MsgBox('Renaming VB-CABLE endpoints changes names used by other apps such as OBS, Discord or VoiceMeeter and restarts the Windows Audio service, which may interrupt active audio or calls.' + #13#10#13#10 + 'Continue?', mbConfirmation, MB_YESNO) <> IDYES then
      Result := False;
  end;
end;
