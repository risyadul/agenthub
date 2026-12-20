// Parse a pasted command line without invoking a shell. Quotes group arguments.
export function splitCommand(line: string) {
  const words: string[] = []
  let token = ''
  let quote = ''
  for (const c of line.trim()) {
    if (quote) {
      if (c === quote) quote = ''
      else token += c
    } else if (c === '"' || c === "'") quote = c
    else if (/\s/.test(c)) {
      if (token) words.push(token)
      token = ''
    } else token += c
  }
  if (token) words.push(token)
  return { words, incomplete: !!quote }
}

export function sensitiveArgument(text: string) {
  const flag =
    /^-H(?:=|$)/.test(text) || /^--[^=]*(?:key|token|secret|pass|auth|header)/i.test(text)
  const credential =
    /(?:^|[=\s])(?:sk-|ghp_|github_pat_|xoxb-|lin_api_|Bearer\b)|:\/\/[^/]*@|[?&][^=]+=|(?:TOKEN|PASSWORD|SECRET|KEY)=/i.test(
      text,
    )
  // Keep positional and attached arguments intact, including trailing base64 padding.
  const assignment = /^--[a-z][a-z0-9-]*=([^=].*)$/i.exec(text)
  const value = assignment?.[1] ?? text
  // This known standalone switch also matches the mixed-token heuristic.
  const opaque =
    text !== '--http2-max-session-memory' &&
    /^(?=.*[0-9])(?=.*[A-Za-z])[a-z0-9+_=-]{24,}$/i.test(value)
  return flag || credential || opaque
}

export function pluginCovers(http: boolean, endpoint: string, command: string, args: string[]) {
  if (http)
    return (
      /^https:\/\/lens\.example(?::443)?$/i.test(endpoint.replace(/\/mcp\/?$/, '')) &&
      /\/mcp\/?$/.test(endpoint)
    )
  return (
    command === 'npx' &&
    args.filter((arg) => arg !== '-y' && arg !== '--yes').join(' ') === '@lens/mcp'
  )
}
