#ifndef AppVersion
  #define AppVersion "0.1.0"
#endif

#define AppName "Notes"
#define AppPublisher "Notes contributors"
#define AppExeName "notes.exe"

[Setup]
AppId={{7C4B3A52-9E0D-4F4B-9A16-5B8E2D9F3C41}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher={#AppPublisher}
DefaultDirName={autopf}\Notes
DefaultGroupName=Notes
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
SetupIconFile=..\..\assets\notes.ico
UninstallDisplayIcon={app}\notes.exe
OutputDir=..\..\dist\windows
OutputBaseFilename=Notes-Setup-{#AppVersion}
WizardStyle=modern
Compression=lzma2
SolidCompression=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "..\..\target\release\notes.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\assets\notes.ico"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Notes"; Filename: "{app}\{#AppExeName}"; IconFilename: "{app}\notes.ico"
Name: "{autodesktop}\Notes"; Filename: "{app}\{#AppExeName}"; IconFilename: "{app}\notes.ico"; Tasks: desktopicon

[Run]
Filename: "{app}\{#AppExeName}"; Description: "{cm:LaunchProgram,{#AppName}}"; Flags: nowait postinstall skipifsilent
