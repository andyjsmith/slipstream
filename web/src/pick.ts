// Finds the files in what the browser hands over.

import type { LocalFile } from './transfers.ts'

/** What the user dropped, with everything in the folders. Call it right in the event: later the browser forgets them. */
export function filesOf(data: DataTransfer): Promise<LocalFile[]> {
  const items = [...data.items].filter((i) => i.kind === 'file')
  const found = items.map((i) => {
    const entry = i.webkitGetAsEntry()
    const file = i.getAsFile()
    return entry ? walk(entry) : Promise.resolve(file ? plain([file]) : [])
  })
  return Promise.all(found).then((all) => all.flat())
}

/** Files from an input element, for example. One for folders gives their paths too. */
export function plain(files: Iterable<File>): LocalFile[] {
  const out: LocalFile[] = []
  const folders = new Set<string>()
  for (const content of files) {
    const path = (content.webkitRelativePath || content.name).split('/')
    for (let i = 1; i < path.length; i++) {
      const folder = path.slice(0, i)
      const key = folder.join('/')
      if (!folders.has(key)) out.push({ path: folder, content: undefined })
      folders.add(key)
    }
    out.push({ path, content })
  }
  return out
}

async function walk(entry: FileSystemEntry, above: string[] = []): Promise<LocalFile[]> {
  const path = [...above, entry.name]
  if (entry.isFile) {
    const content = await new Promise<File>((ok, no) => (entry as FileSystemFileEntry).file(ok, no))
    return [{ path, content }]
  }
  const reader = (entry as FileSystemDirectoryEntry).createReader()
  const out: LocalFile[] = [{ path, content: undefined }]
  // It gives them in parts, and none when there are no more.
  for (;;) {
    const some = await new Promise<FileSystemEntry[]>((ok, no) => reader.readEntries(ok, no))
    if (!some.length) return out
    for (const e of some) out.push(...(await walk(e, path)))
  }
}
