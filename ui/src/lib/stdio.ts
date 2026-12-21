export const identifier = /^[a-zA-Z0-9_-]{1,64}$/

const credentialFlag =
  /^-H|^-[pu]|^--[^=]*(key|token|secret|pass|auth|header|credential|cookie|bearer|pwd|signature)/i
const credential =
  /(?:^|[=\s])(?:sk-|ghp_|github_pat_|xoxb-|lin_api_|Bearer\b)|:\/\/[^/]*@|[?&][^=]+=|(?:key|token|secret|pass|auth|credential|header|pwd|cookie|signature|bearer|private)[a-z0-9_.-]*\s*\+?=/i

// Keep the assignment boundary and the narrower opacity exception in sync
// with hub-core's redactor. A terminal '=' or '==' can be token padding.
const assignment = /^(--[a-z][a-z0-9_-]*)=(?=[^=])/i
const longOption = /^--[a-z]+[0-9]{0,2}([-_][a-z]+){2,}$/

const opaque = /^[a-z0-9+/_=-]{24,}$/i

export function sensitiveArgument(text: string) {
  if (credential.test(text)) return true
  let value = text
  for (;;) {
    if (credentialFlag.test(value)) return true
    const match = assignment.exec(value)
    if (!match) return opaque.test(value) && (value !== text || !longOption.test(value))
    if (opaque.test(match[1]) && !longOption.test(match[1])) return true
    value = value.slice(match[0].length)
  }
}
