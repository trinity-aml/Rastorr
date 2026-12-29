// The clipboard of the browser is only there over HTTPS, and most servers at home have none.
export const copyText = async (text: string) => {
  try {
    await navigator.clipboard.writeText(text)
    return true
  } catch {
    const field = document.createElement('textarea')
    field.value = text
    field.setAttribute('readonly', '')
    field.style.cssText = 'position:fixed;top:0;opacity:0'
    // a modal dialog lets nothing outside of it be selected
    const place = document.querySelector('[role=dialog]:last-of-type') || document.body
    const focused = document.activeElement as HTMLElement | null
    place.appendChild(field)
    field.select()
    field.setSelectionRange(0, text.length)
    try {
      return document.execCommand('copy')
    } catch {
      return false
    } finally {
      field.remove()
      focused?.focus?.()
    }
  }
}
