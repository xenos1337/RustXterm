; Inno Setup script for the Windows installer (CI builds it after `cargo build --release`):
;   iscc /DAppVersion=0.2.0 packaging\windows\rustxterm.iss
; Output: dist\RustXterm-<version>-windows-x64-setup.exe
;
; Installs for the current user without admin rights (the setup offers an
; all-users install too). Running a newer setup upgrades in place; RustXterm's
; in-app updater runs it silently (see src/update.rs).

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#define Root SourcePath + "..\..\"

[Setup]
; Never change the AppId: Windows uses it to recognise upgrades and the uninstaller.
AppId={{1DBF935D-A960-4C3F-BFE7-EE7A7FBF22CF}
AppName=RustXterm
AppVersion={#AppVersion}
AppVerName=RustXterm {#AppVersion}
AppPublisher=xenos
AppPublisherURL=https://github.com/xenos1337/RustXterm
AppSupportURL=https://github.com/xenos1337/RustXterm/issues
AppUpdatesURL=https://github.com/xenos1337/RustXterm/releases
DefaultDirName={autopf}\RustXterm
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
OutputDir={#Root}dist
OutputBaseFilename=RustXterm-{#AppVersion}-windows-x64-setup
SetupIconFile={#Root}assets\rustxterm.ico
UninstallDisplayIcon={app}\rustxterm.exe
UninstallDisplayName=RustXterm
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#Root}target\release\rustxterm.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Root}LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\RustXterm"; Filename: "{app}\rustxterm.exe"
Name: "{autodesktop}\RustXterm"; Filename: "{app}\rustxterm.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\rustxterm.exe"; Description: "{cm:LaunchProgram,RustXterm}"; Flags: nowait postinstall skipifsilent
; In-app updates run this setup with /VERYSILENT /RELAUNCH=1: start the new version
; afterwards and reopen the sessions that were open.
Filename: "{app}\rustxterm.exe"; Parameters: "--restore"; Flags: nowait runasoriginaluser; Check: Relaunch

[Code]
function Relaunch: Boolean;
begin
  Result := WizardSilent and (ExpandConstant('{param:RELAUNCH|0}') = '1');
end;

// Exec with ewWaitUntilTerminated has no deadline. Keep the child handle
// to enforce the same ten-second limit as the portable updater.
type
  TUpdateStartup = record
    Size: LongWord;
    Reserved, Desktop, Title: THandle;
    X, Y, XSize, YSize, XChars, YChars, Fill, Flags: LongWord;
    Show, ReservedSize: Word;
    ReservedData, StdIn, StdOut, StdErr: THandle;
  end;
  TUpdateProcess = record
    ProcessHandle, ThreadHandle: THandle;
    ProcessId, ThreadId: LongWord;
  end;

function StartCheck(Application, CommandLine: String; ProcessAttrs, ThreadAttrs: THandle;
  Inherit: Boolean; Flags: LongWord; Env, Dir: THandle; var Info: TUpdateStartup;
  var Child: TUpdateProcess): Boolean;
  external 'CreateProcessW@kernel32.dll stdcall';
function WaitCheck(Handle: THandle; Timeout: LongWord): LongWord;
  external 'WaitForSingleObject@kernel32.dll stdcall';
function ExitCheck(Handle: THandle; var Code: LongWord): Boolean;
  external 'GetExitCodeProcess@kernel32.dll stdcall';
function StopCheck(Handle: THandle; Code: LongWord): Boolean;
  external 'TerminateProcess@kernel32.dll stdcall';
function CloseCheck(Handle: THandle): Boolean;
  external 'CloseHandle@kernel32.dll stdcall';

function CheckUpdate(Exe: String): Boolean;
var
  Info: TUpdateStartup;
  Child: TUpdateProcess;
  Code: LongWord;
begin
  Result := False;
  Info.Size := SizeOf(Info);
  if not StartCheck(Exe, '"' + Exe + '" --check-update {#AppVersion}',
    0, 0, False, 0, 0, 0, Info, Child) then Exit;
  CloseCheck(Child.ThreadHandle);
  try
    if WaitCheck(Child.ProcessHandle, 10000) = 0 then
      Result := ExitCheck(Child.ProcessHandle, Code) and (Code = 73)
    else
      StopCheck(Child.ProcessHandle, 1);
  finally
    CloseCheck(Child.ProcessHandle);
  end;
end;

// Require the requested release, installer and embedded binary to agree.
function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := '';
  if WizardSilent or (ExpandConstant('{param:UPDATE|0}') = '1') then
  begin
    ExtractTemporaryFile('rustxterm.exe');
    if ((ExpandConstant('{param:UPDATE|0}') = '1') and
        (ExpandConstant('{param:EXPECTED|}') <> '{#AppVersion}')) or
       not CheckUpdate(ExpandConstant('{tmp}\rustxterm.exe')) then
      Result := 'The staged RustXterm update failed its self-check.';
  end;
end;
