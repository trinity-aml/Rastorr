const TYPES: Record<string, string> = { mp4: 'video/mp4', webm: 'video/webm', ogg: 'video/ogg', ogv: 'video/ogg' }

// '' for files that browsers do not know
export const getMimeType = (address: string) => TYPES[address.split('?')[0].split('.').pop()!.toLowerCase()] || ''
