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
