// Generated links leave the app; a Words hook edits the trusted generated `<a>` tag.
export const externalLinks = {
  a: (html: string) => html.replace("<a ", '<a target="_blank" rel="noreferrer" '),
}
