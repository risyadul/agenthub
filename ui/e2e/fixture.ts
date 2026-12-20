import { spawnSync, type ChildProcess } from 'node:child_process'
import { lstatSync } from 'node:fs'
import { basename, resolve } from 'node:path'

export const windows = process.platform === 'win32'

export function fixtureEnv(home: string) {
  return {
    HOME: home,
    USERPROFILE: home,
    APPDATA: resolve(home, 'APPDATA'),
    LOCALAPPDATA: resolve(home, 'LOCALAPPDATA'),
    CODEX_HOME: resolve(home, '.codex'),
    PATH: resolve(home, 'bin'),
    ...(windows ? { SystemRoot: process.env.SystemRoot } : {}),
  }
}

// Windows PowerShell 5.1 runs on .NET Framework. Read the owner and DACL
// directly, without a provider path, account-name translation, or pipeline
// enumeration. Check the same file descriptor invariants as verify_descriptor.
const inspect = `
$ErrorActionPreference = 'Stop'
try {
  $user = [System.Security.Principal.WindowsIdentity]::GetCurrent().User.Value
  if (!$user) { exit 10 }
} catch { exit 10 }
try {
  $sections = [System.Security.AccessControl.AccessControlSections]'Owner, Access'
  $security = [System.IO.File]::GetAccessControl($env:RELAY_FIXTURE, $sections)
  $sd = [System.Security.AccessControl.RawSecurityDescriptor]::new($security.GetSecurityDescriptorBinaryForm(), 0)
} catch { exit 11 }
if ($sd.Owner.Value -cne $user) { exit 12 }
if (!$security.AreAccessRulesProtected) { exit 13 }
if ($null -eq $sd.DiscretionaryAcl) { exit 14 }
if ($sd.DiscretionaryAcl.Count -ne 1) { exit 15 }
$ace = $sd.DiscretionaryAcl[0]
if ($ace.AceType -ne [System.Security.AccessControl.AceType]::AccessAllowed) { exit 16 }
if ($ace.AceFlags -ne [System.Security.AccessControl.AceFlags]::None) { exit 17 }
if ($ace.SecurityIdentifier.Value -cne $user) { exit 18 }
if ($ace.AccessMask -ne [int][System.Security.AccessControl.FileSystemRights]::FullControl) { exit 19 }
exit 0
`

const failures: Record<number, string> = {
  10: 'read current user SID',
  11: 'read owner and DACL',
  12: 'owner must be the current user SID',
  13: 'DACL must be protected',
  14: 'DACL must be present',
  15: 'DACL must have exactly one ACE',
  16: 'ACE must grant access',
  17: 'ACE must be explicit with no inheritance flags',
  18: 'ACE must name the current user SID',
  19: 'ACE must grant exactly full control',
}

export class FixturePermissionError extends Error {}

export function assertRestricted(path: string) {
  const file = resolve(path)
  const fail = (reason: string): never => {
    // Never include the user profile, SID, descriptor or child output.
    throw new FixturePermissionError(`Private file check failed for ${basename(file)} — ${reason}`)
  }
  let stat
  try {
    stat = lstatSync(file, { throwIfNoEntry: false })
  } catch {
    return fail('could not inspect file metadata')
  }
  if (!stat) return fail('file missing')
  if (!stat.isFile() || stat.nlink !== 1) return fail('expected a regular single-link file')
  if (!windows) {
    if ((stat.mode & 0o777) !== 0o600) fail('expected mode 0600')
    return
  }
  const system = process.env.SystemRoot
  if (!system) return fail('SystemRoot unavailable')
  const shell = resolve(system, 'System32', 'WindowsPowerShell', 'v1.0', 'powershell.exe')
  const { status, error } = spawnSync(
    shell,
    [
      '-NoProfile',
      '-NonInteractive',
      '-EncodedCommand',
      Buffer.from(inspect, 'utf16le').toString('base64'),
    ],
    {
      env: { ...process.env, RELAY_FIXTURE: file },
      windowsHide: true,
      timeout: 15000,
      stdio: 'ignore',
    },
  )
  if (error || status === null) return fail('PowerShell could not complete')
  if (status !== 0) fail(failures[status] ?? 'PowerShell script execution')
}

export function checkSeed(home: string) {
  for (const file of ['.claude.json', '.codex/config.toml', '.gemini/config/mcp_config.json']) {
    assertRestricted(resolve(home, file))
  }
}

// Wait for Windows to release the instance lock and pinned directory handles.
export async function stopServer(server: ChildProcess) {
  if (server.exitCode !== null || server.signalCode !== null) return
  await new Promise<void>((done) => {
    server.once('exit', () => done())
    server.kill()
  })
}
