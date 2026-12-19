; Inno Setup 6 腳本：rexult 的 Windows 安裝程式。由 build-installer.ps1 呼叫，不必手動編。
; 安裝檔不含任何 Ultima VII 原版資料與譯文；安裝時只請使用者指定原版遊戲資料夾（可略過，之後改捷徑）。
#ifndef AppVersion
  #define AppVersion "0.1.0"
#endif
#ifndef BinPath
  #define BinPath "..\..\target\release\rexult-game.exe"
#endif
#ifndef OutDir
  #define OutDir "..\..\dist"
#endif

[Setup]
AppId={{6B0E5C54-2F0B-4E52-9D0A-7E1C9A2B4D31}
AppName=rexult
AppVersion={#AppVersion}
AppPublisher=rexult
DefaultDirName={autopf}\rexult
DefaultGroupName=rexult
UninstallDisplayIcon={app}\rexult-game.exe
SetupIconFile=..\icons\rexult.ico
LicenseFile=..\..\COPYING
OutputDir={#OutDir}
OutputBaseFilename=rexult-{#AppVersion}-windows-x64-setup
Compression=lzma2
SolidCompression=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
WizardStyle=modern

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "chinesetraditional"; MessagesFile: "compiler:Languages\ChineseTraditional.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[Files]
Source: "{#BinPath}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\COPYING"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
; 資料夾以第一個參數傳給 rexult-game；留空就不帶參數（改用環境變數 REXULT_GAME_DIR）。
Name: "{group}\rexult"; Filename: "{app}\rexult-game.exe"; Parameters: "{code:GameDirParam}"; WorkingDir: "{app}"
Name: "{autodesktop}\rexult"; Filename: "{app}\rexult-game.exe"; Parameters: "{code:GameDirParam}"; WorkingDir: "{app}"; Tasks: desktopicon

[Code]
var
  GameDirPage: TInputDirWizardPage;

procedure InitializeWizard;
begin
  GameDirPage := CreateInputDirPage(wpSelectDir, 'Ultima VII 遊戲資料夾 / Game data folder',
    '原版遊戲放在哪裡？ / Where is the original game?',
    '請選擇你自己的 Ultima VII 原版資料夾（內含 STATIC，或 blackgate／serpentisle 子資料夾）。本安裝程式不含遊戲資料。可留空，之後再改捷徑。' + #13#10 +
    'Pick your own copy of Ultima VII (containing STATIC, or blackgate/serpentisle subfolders). The installer ships no game data. May be left empty.',
    False, '');
  GameDirPage.Add('');
  GameDirPage.Values[0] := '';
end;

function GameDirParam(Param: String): String;
begin
  if GameDirPage.Values[0] = '' then
    Result := ''
  else
    Result := '"' + GameDirPage.Values[0] + '"';
end;
