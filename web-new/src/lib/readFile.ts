// `file.arrayBuffer()` is too new for some browsers
export const readBytes = (file: Blob) =>
  new Promise<Uint8Array>((resolve, reject) => {
    const reader = new FileReader()
    reader.onload = () => resolve(new Uint8Array(reader.result as ArrayBuffer))
    reader.onerror = () => reject(reader.error || new Error('The file cannot be read'))
    reader.readAsArrayBuffer(file)
  })

export const readText = async (file: Blob) => new TextDecoder().decode(await readBytes(file))
