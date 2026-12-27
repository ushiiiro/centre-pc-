[Setup]
AppId=CentrePC.ushiiiro
AppName=Centre PC
AppVersion={#AppVersion}
AppPublisher=ushiiiro
AppCopyright=Copyright (c) 2026 ushiiiro. All Rights Reserved.
LicenseFile=..\LICENSE.txt
DefaultDirName={localappdata}\Programs\Centre PC
DefaultGroupName=Centre PC
DisableDirPage=yes
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\target\installer
OutputBaseFilename=Centre-PC-Setup
SetupIconFile=CentrePC.ico
UninstallDisplayIcon={app}\desktop-app.exe
CloseApplications=yes
RestartApplications=no
WizardStyle=modern

[Languages]
Name: "french"; MessagesFile: "compiler:Languages\French.isl"

[Files]
Source: "..\target\release\desktop-app.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\tools\presentmon\PresentMon-2.6.1-x64.exe"; DestDir: "{app}\tools\presentmon"; Flags: ignoreversion
Source: "..\tools\presentmon\LICENSE.txt"; DestDir: "{app}\tools\presentmon"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Centre PC"; Filename: "{app}\desktop-app.exe"

[Run]
Filename: "{app}\desktop-app.exe"; Description: "Ouvrir Centre PC"; Flags: nowait postinstall skipifsilent

[Code]
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Existing: String;
  RunKey: String;
begin
  if CurUninstallStep = usUninstall then begin
    RunKey := 'Software\Microsoft\Windows\CurrentVersion\Run';
    if RegQueryStringValue(HKCU, RunKey, 'Centre PC', Existing) then
      if CompareText(Existing, '"' + ExpandConstant('{app}\desktop-app.exe') + '" --startup') = 0 then
        RegDeleteValue(HKCU, RunKey, 'Centre PC');
  end;
end;
