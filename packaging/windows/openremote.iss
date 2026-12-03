; The Windows installer (Inno Setup 6):
;   ISCC /DAppVersion=0.1.0 /DOutputName=openremote-0.1.0-windows-x86_64-setup packaging\windows\openremote.iss
; It installs for the current user (no administrator needed; the dialog
; offers all users), adds OpenRemote to the Start menu and an uninstaller.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef OutputName
  #define OutputName "openremote-setup"
#endif
#define Root "..\.."

[Setup]
; Keeps upgrades and the uninstaller pointing at the same installation.
AppId={{B1A6294A-ACE8-4AEE-BB84-CC4A5BB4B079}
AppName=OpenRemote
AppVersion={#AppVersion}
AppVerName=OpenRemote {#AppVersion}
AppPublisher=OpenRemote
AppPublisherURL=https://github.com/OkkyRoyDirgantara/open-remote
AppSupportURL=https://github.com/OkkyRoyDirgantara/open-remote/issues
VersionInfoVersion={#AppVersion}
DefaultDirName={autopf}\OpenRemote
DefaultGroupName=OpenRemote
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir={#Root}\dist
OutputBaseFilename={#OutputName}
SetupIconFile={#Root}\assets\appicon.ico
UninstallDisplayIcon={app}\openremote.exe
UninstallDisplayName=OpenRemote
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
CloseApplications=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#Root}\target\release\openremote.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Root}\README.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\OpenRemote"; Filename: "{app}\openremote.exe"
Name: "{autodesktop}\OpenRemote"; Filename: "{app}\openremote.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\openremote.exe"; Description: "{cm:LaunchProgram,OpenRemote}"; Flags: nowait postinstall skipifsilent
