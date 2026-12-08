const shapes = {
  quiz: (
    <>
      <circle cx="5" cy="5" r="2" />
      <circle cx="5" cy="12" r="2" />
      <circle cx="5" cy="19" r="2" />
      <path d="M11 5h10M11 12h10M11 19h10" />
    </>
  ),
  copy: (
    <>
      <rect x="8" y="8" width="13" height="13" rx="2" />
      <path d="M16 8V5a2 2 0 0 0-2-2H5a2 2 0 0 0-2 2v9a2 2 0 0 0 2 2h3" />
    </>
  ),
  check: <path d="m5 12 4 4L19 6" />,
  regenerate: (
    <>
      <path d="M20 11a8 8 0 1 0-2.3 6.7" />
      <path d="M20 4v7h-7" />
    </>
  ),
  edit: (
    <>
      <path d="m16 4 4 4M4 20l4.5-1L20 7.5A2.5 2.5 0 0 0 16.5 4L5 15.5 4 20Z" />
    </>
  ),
}

export function AnswerActionIcon({ name }: { name: keyof typeof shapes }) {
  return (
    <svg
      viewBox="0 0 24 24"
      width="18"
      height="18"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.7"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      focusable="false"
      data-icon={name}
    >
      {shapes[name]}
    </svg>
  )
}
