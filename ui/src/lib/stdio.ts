export const identifier = /^[a-zA-Z0-9_-]{1,64}$/

export function sensitiveArgument(text: string) {
  if (
    /^-H|^-[pu]|^--[^=]*(key|token|secret|pass|auth|header|credential|cookie|bearer|pwd|signature)/i.test(
      text,
    ) ||
    /(?:^|[=\s])(?:sk-|ghp_|github_pat_|xoxb-|lin_api_|Bearer\b)|:\/\/[^/]*@|[?&][^=]+=|(?:TOKEN|PASSWORD|SECRET|KEY)=/i.test(
      text,
    )
  )
    return true
  // Only strip a long-option name when a real value follows. The final
  // one or two '=' characters may belong to a padded positional token.
  const assignment = /^--[a-z][a-z0-9_-]*=([^=].*)$/i.exec(text)
  const value = assignment?.[1] ?? text
  return (
    text !== '--http2-max-session-memory' &&
    /^[a-z0-9+/_=-]{24,}$/i.test(value) &&
    (!text.startsWith('--') || !!assignment || /[0-9=]/.test(value))
  )
}
