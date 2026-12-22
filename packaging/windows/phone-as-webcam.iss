; Inno Setup script for phone-as-webcam (Windows x64).
;
; Build through packaging/windows/build-installer.ps1. The script supplies:
;   AppVersion, SourceExe, SetupIcon, IncludeVendor, RenameScript, NoticeFile,
;   OutputDir (and VendorInstaller/VendorInstallerName when bundling VB-CABLE)
; and pins/verifies the official unmodified VB-CABLE installer when included.
;
; The full VB-CABLE notice is not shown as a pre-install Information page; it
; lives behind the "Terms & Conditions" button on the Welcome page (opened in
; the default text viewer), in the Start Menu and in the installed folder.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef SourceExe
  #define SourceExe "..\..\dist\phone-as-webcam-ui.exe"
#endif
; P.A.W. tile (16-256 px) used for the setup executable, Start Menu shortcuts
; and "Apps & features". The host exe carries the same icon as a PE resource.
#ifndef SetupIcon
  #define SetupIcon "..\..\brand\icon\app.ico"
#endif
#ifndef IncludeVendor
  #define IncludeVendor "1"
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
SetupIconFile={#SetupIcon}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
DisableWelcomePage=no
VersionInfoCompany={#AppPublisher}
VersionInfoDescription={#AppName} - Nothing in between.
VersionInfoProductName={#AppName}
VersionInfoProductTextVersion={#AppVersion}
UninstallDisplayName={#AppName} {#AppVersion}
UninstallDisplayIcon={app}\{#AppExeName}

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
#if IncludeVendor == "1"
Name: "vbcable"; Description: "Install official VB-CABLE virtual audio driver (third-party, unmodified package; may ask you to reboot)"; GroupDescription: "Microphone support (optional, requires Administrator):"; Flags: unchecked
#endif
Name: "renameendpoints"; Description: "Rename standard VB-CABLE endpoints to ""phone as webcam microphone"" and ""phone as webcam playback"" (changes existing OBS/Discord/VoiceMeeter endpoint names; requires Administrator)"; GroupDescription: "Microphone support (optional, requires Administrator):"; Flags: unchecked

[Files]
Source: "{#SourceExe}"; DestDir: "{app}"; DestName: "{#AppExeName}"; Flags: ignoreversion
Source: "{#RenameScript}"; DestDir: "{app}\tools"; Flags: ignoreversion
Source: "{#NoticeFile}"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#NoticeFile}"; DestDir: "{tmp}"; DestName: "VB-CABLE-NOTICE.txt"; Flags: dontcopy
Source: "run-endpoint-setup.cmd"; DestDir: "{app}"; Flags: ignoreversion
#if IncludeVendor == "1"
Source: "{#VendorInstaller}"; DestDir: "{tmp}\vbcable"; DestName: "{#VendorInstallerName}"; Flags: deleteafterinstall; Tasks: vbcable
#endif

[Icons]
Name: "{group}\{#AppName}"; Filename: "{app}\{#AppExeName}"; IconFilename: "{app}\{#AppExeName}"; Comment: "phone-as-webcam - Nothing in between."
Name: "{group}\P.A.W. Microphone setup (name VB-CABLE endpoints)"; Filename: "{app}\run-endpoint-setup.cmd"; WorkingDir: "{app}"; IconFilename: "{app}\{#AppExeName}"
Name: "{group}\VB-CABLE third-party notice"; Filename: "{app}\VB-CABLE-NOTICE.txt"

[Run]
#if IncludeVendor == "1"
Filename: "{tmp}\vbcable\{#VendorInstallerName}"; StatusMsg: "Running the official VB-CABLE installer..."; Flags: waituntilterminated; Tasks: vbcable
#endif
Filename: "{sys}\WindowsPowerShell\v1.0\powershell.exe"; Parameters: "-NoProfile -ExecutionPolicy Bypass -File ""{app}\tools\rename-vbcable-endpoints.ps1"" -RestartAudioService -Elevate"; StatusMsg: "Naming the P.A.W. microphone endpoints..."; Flags: waituntilterminated runhidden; Tasks: renameendpoints

[UninstallRun]
Filename: "{sys}\WindowsPowerShell\v1.0\powershell.exe"; Parameters: "-NoProfile -ExecutionPolicy Bypass -File ""{app}\tools\rename-vbcable-endpoints.ps1"" -Restore -Elevate"; RunOnceId: "PawRestoreVbCableEndpointNames"; Flags: waituntilterminated runhidden

[Code]
procedure ShowTermsClick(Sender: TObject);
var
  ErrorCode: Integer;
  NoticePath: String;
begin
  ExtractTemporaryFile('VB-CABLE-NOTICE.txt');
  NoticePath := ExpandConstant('{tmp}\VB-CABLE-NOTICE.txt');
  if not ShellExec('open', NoticePath, '', '', SW_SHOWNORMAL, ewNoWait, ErrorCode) then
    MsgBox('Could not open the third-party terms and conditions (' + NoticePath + '). Error code: ' + IntToStr(ErrorCode), mbError, MB_OK);
end;

procedure InitializeWizard();
var
  TermsButton: TNewButton;
begin
  { Keep the long VB-CABLE notice out of the install flow: a single button on
    the Welcome page opens the full text in the default .txt viewer. }
  TermsButton := TNewButton.Create(WizardForm);
  with TermsButton do
  begin
    Parent := WizardForm.WelcomePage;
    Left := WizardForm.WelcomeLabel2.Left;
    Top := WizardForm.WelcomeLabel2.Top + WizardForm.WelcomeLabel2.Height + ScaleY(16);
    Width := ScaleX(190);
    Height := WizardForm.NextButton.Height;
    Caption := 'Terms && Conditions';
    OnClick := @ShowTermsClick;
  end;
end;

function NextButtonClick(CurPageID: Integer): Boolean;
begin
  Result := True;
  if (CurPageID = wpSelectTasks) and WizardIsTaskSelected('renameendpoints') then
  begin
    if MsgBox('Renaming VB-CABLE endpoints changes names used by other apps such as OBS, Discord or VoiceMeeter and restarts the Windows Audio service, which may interrupt active audio or calls.' + #13#10#13#10 + 'Continue?', mbConfirmation, MB_YESNO) <> IDYES then
      Result := False;
  end;
end;
