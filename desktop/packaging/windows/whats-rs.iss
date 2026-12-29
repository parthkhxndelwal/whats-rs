; Maintained per-user Windows installer for whats-rs Preview.
;
; Build it from a verified, extracted portable package with:
;
;   pwsh ./packaging/assemble-desktop-release.ps1 ^
;        -PackageZip <package.zip> -Version <version> -OutputDirectory <dir>
;
; Or invoke Inno Setup 6.3+ directly (all paths must be absolute):
;
;   iscc /Qp /DVersion=1.0.0 /DNumericVersion=1.0.0.0 ^
;        /DStageDir=C:\path\to\extracted-package ^
;        /DOutputDir=C:\path\to\output ^
;        /DIconFile=C:\path\to\repo\crates\dak\assets\icon.ico ^
;        desktop\packaging\windows\whats-rs.iss
;
; desktop/src/notify.rs checks the shortcut lines here. The identity, AppId, publisher, URLs and
; payload are maintained for parthkhxndelwal/whats-rs. Installation is per-user
; under %LOCALAPPDATA%\Programs, needs no administrator rights, and preserves
; the separate whats-rs-preview profile and credential data on update/uninstall.

#ifndef Version
  #error Version must be defined on the ISCC command line (for example 1.0.0)
#endif
#ifndef NumericVersion
  #error NumericVersion must be defined on the ISCC command line (for example 0.23.0.0)
#endif
#ifndef StageDir
  #error StageDir must be defined on the ISCC command line (the extracted package root)
#endif
#ifndef OutputDir
  #error OutputDir must be defined on the ISCC command line
#endif
#ifndef IconFile
  #error IconFile must be defined on the ISCC command line
#endif

#define AppName "whats-rs Preview"
#define AppExeName "whats-rs.exe"
#define AppPublisher "Parth Khandelwal"
#define AppURL "https://github.com/parthkhxndelwal/whats-rs"
#define AppSupportURL "https://github.com/parthkhxndelwal/whats-rs/issues"
#define AppUpdatesURL "https://github.com/parthkhxndelwal/whats-rs/releases"

[Setup]
; Never change: this AppId is how Windows and Inno Setup tell upgrades apart.
; It is unique to whats-rs and must not reuse any upstream project identifier.
AppId={{1D77EE41-1268-4368-8ACF-58886D2C5E2E}
AppName={#AppName}
AppVersion={#Version}
AppVerName={#AppName} {#Version}
AppPublisher={#AppPublisher}
AppPublisherURL={#AppURL}
AppSupportURL={#AppSupportURL}
AppUpdatesURL={#AppUpdatesURL}
AppCopyright=Copyright (c) 2026 Parth Khandelwal and contributors
DefaultDirName={localappdata}\Programs\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
LicenseFile={#StageDir}\LICENSE
OutputDir={#OutputDir}
OutputBaseFilename=whats-rs-v{#Version}-x86_64-pc-windows-msvc-setup
SetupIconFile={#IconFile}
UninstallDisplayIcon={app}\{#AppExeName}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
RestartApplications=no
VersionInfoVersion={#NumericVersion}
VersionInfoDescription={#AppName} installer
VersionInfoProductName={#AppName}
VersionInfoCompany={#AppPublisher}
VersionInfoCopyright=Copyright (c) 2026 Parth Khandelwal and contributors

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "Additional shortcuts:"; Flags: unchecked

[Files]
; Install the complete verified portable layout (whats-rs.exe, runtime/, bridge/,
; media/, desktop/, desktop-crates/, licenses/ and root notices) unchanged.
Source: "{#StageDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExeName}"; AppUserModelID: "dev.whats-rs.preview"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExeName}"; Tasks: desktopicon; AppUserModelID: "dev.whats-rs.preview"

[Run]
Filename: "{app}\{#AppExeName}"; Description: "Launch {#AppName}"; Flags: nowait postinstall skipifsilent
