import { Component, type ReactNode } from 'react'

import i18n from '~/i18n'

interface Props {
  children: ReactNode
  // over the page and not in it
  isOver?: boolean
  // another place is worth another try
  place?: string
}

// A fault in one part of the page leaves the rest of it usable.
export class Guard extends Component<Props> {
  state: { error?: Error } = {}

  static getDerivedStateFromError(error: Error) {
    return { error }
  }

  componentDidUpdate({ place }: Props) {
    if (this.state.error && place !== this.props.place) this.setState({ error: undefined })
  }

  render() {
    const { error } = this.state
    if (!error) return this.props.children
    return (
      <div className={`box fault ${this.props.isOver ? 'fault-over' : ''}`} role='alert'>
        <h2>{i18n.t('ActionFailed')}</h2>
        <p className='soft'>{error.message}</p>
        <button type='button' className='button' onClick={() => window.location.reload()}>
          {i18n.t('WAF.Retry')}
        </button>
      </div>
    )
  }
}
