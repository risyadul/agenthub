const marks = [
  ['cl', 'M14.6 12.2a4.5 5.2 0 1 0 0 7.6M18.2 10.9v10.2h6.2'],
  ['cx', 'M14.6 12.2a4.5 5.2 0 1 0 0 7.6M18 10.9l6.8 10.2M24.8 10.9 18 21.1'],
  ['ag', 'M6.8 21.1 10.7 10.9l3.9 10.2M8.1 17.7h5.2M24.4 12.1A4.3 5.2 0 1 0 25.2 18.6V16.2H22'],
] as const

export function Mark({ index }: { index: number }) {
  const [tone, glyph] = marks[index] ?? marks[2]
  return (
    <svg viewBox="0 0 32 32" aria-hidden="true" className="mark">
      <rect
        x="1.5"
        y="1.5"
        width="29"
        height="29"
        rx="7.5"
        fill={`var(--mark-${tone}-bg)`}
        stroke={`var(--mark-${tone}-border)`}
        strokeWidth="1.5"
      />
      <path
        d={glyph}
        fill="none"
        stroke={`var(--mark-${tone}-fg)`}
        strokeWidth="2.25"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  )
}

export function Brand({ style }: { style: string }) {
  return (
    <span className="brand flex items-center gap-2.5">
      <svg viewBox="0 0 36 36" width="32" aria-hidden="true" fill="var(--accent)">
        {style === 'folio' ? (
          Array.from({ length: 12 }, (_, i) => (
            <ellipse cx="18" cy="9" rx="2.5" ry="8" key={i} transform={`rotate(${i * 30} 18 18)`} />
          ))
        ) : style === 'relay' ? (
          [0, 1, 2].map((i) => (
            <path
              key={i}
              transform={`translate(0 ${i * 9})`}
              d="M2 10 17 1q1-1 2 0l15 9-6 4-10-6-10 6Z"
            />
          ))
        ) : (
          <path d="M2 4h8v28H2zm12 8h8v20h-8zM26 4h8v28h-8z" />
        )}
      </svg>
      AgentHub
    </span>
  )
}

// Parallel traces pass through three stacked layers of the hub.
export function Traces() {
  return (
    <svg viewBox="0 0 510 164" preserveAspectRatio="none" className="traces" aria-hidden="true">
      <defs>
        <linearGradient id="trace">
          <stop stopColor="#9282ff" stopOpacity="0" />
          <stop offset=".45" stopColor="#7958fd" />
          <stop offset="1" stopColor="#647afd" />
        </linearGradient>
        <linearGradient id="lid" x2="1" y2=".4">
          <stop stopColor="#b7baff" />
          <stop offset="1" stopColor="#ffffff" />
        </linearGradient>
      </defs>
      {Array.from({ length: 24 }, (_, i) => (
        <path
          key={i}
          fill="none"
          strokeWidth="1.3"
          stroke="url(#trace)"
          opacity=".72"
          d={`M0 ${175 - i * 4} C128 ${180 - i * 8} 126 ${-55 + i * 7} 273 ${61 + i * 1.9} S429 ${186 - i * 8} 525 ${74 - i * 5}`}
        />
      ))}
      {[2, 1, 0].map((i) => (
        <g key={i} transform={`translate(289 ${60 + i * 22})`}>
          <path
            fill="#4d3bd2"
            stroke="#5746d5"
            d="M-61 0v8q0 3 4 5l51 28q6 3 12 0l51-28q4-2 4-5V0"
          />
          <path
            fill={['url(#lid)', '#aba2ff', '#948aff'][i]}
            stroke="#6657ed"
            d="M-57-5-6-33q6-3 12 0L57-5q8 5 0 10L6 33q-6 3-12 0L-57 5q-8-5 0-10Z"
          />
          <circle cx="42" cy="17" r="2" fill="white" />
        </g>
      ))}
      <path
        fill="#5443d8"
        d="m260 59 29-16 29 16-10 6-19-11-19 11zm11 8 18-10 18 10-9 5-9-5-9 5Z"
      />
    </svg>
  )
}

// A deterministic pen-and-ink landscape for the paper header.
export function Hills() {
  return (
    <svg className="hills" viewBox="0 0 360 96" aria-hidden="true">
      <circle cx="222" cy="38" r="25" fill="var(--accent)" />
      {[0, 1, 2].map((layer) => {
        const ridge = Array.from({ length: 181 }, (_, i) => {
          const y =
            95 +
            layer -
            Math.sin((Math.PI * i) / 180) *
              (46 -
                11 * layer +
                12 * Math.sin(0.06 * i + layer * 4) +
                6 * Math.cos(0.13 * i - layer) +
                1.3 * Math.sin(i * 2))
          return [i * 2, y]
        })
        return (
          <g key={layer} stroke="currentColor" strokeWidth=".85">
            <polygon points={ridge.join(' ') + ' 360,96 0,96'} fill="var(--bg)" />
            {ridge.map(([x, y], i) => (
              <path
                key={x}
                d={`M${x} ${y}l${7 - layer * 3} ${(8 + 4 * layer) * (1 + 0.32 * Math.cos(i * 0.22))}`}
              />
            ))}
          </g>
        )
      })}
    </svg>
  )
}
