import styled, { css, keyframes } from 'styled-components'

// It looks the same in the light and in the dark theme
const colors = { background: '#10201d', text: '#fff', faded: '#9db5af', line: 'rgba(255, 255, 255, 0.12)' }
export const paperStyle = {
  background: `radial-gradient(circle at 50% 35%, #1d3d37, ${colors.background} 70%)`,
  color: colors.text,
}

const pulse = keyframes`
  from { transform: scale(1); opacity: 0.7; }
  to { transform: scale(1.35); opacity: 0; }
`

const still = css`
  @media (prefers-reduced-motion: reduce) {
    animation: none;
    transition: none;
  }
`

export const Header = styled.div`
  display: flex;
  justify-content: space-between;
  align-items: center;
  padding: 12px 12px 0 24px;

  h2 {
    margin: 0;
    font-size: 20px;
    font-weight: 500;
  }
`

export const Panel = styled.div`
  display: grid;
  justify-items: center;
  gap: 16px;
  padding: 16px 24px 24px;
  overflow: auto;
`

export const Figures = styled.dl`
  display: grid;
  grid-template-columns: repeat(3, 1fr);
  width: 100%;
  margin: 0;
  text-align: center;

  > div + div {
    border-left: 1px solid ${colors.line};
  }

  dt {
    font-size: 13px;
    color: ${colors.faded};
  }

  dd {
    margin: 4px 0 0;
    font-size: 20px;
    font-variant-numeric: tabular-nums;
  }
`

export const Stage = styled.div`
  position: relative;
  display: grid;
  place-items: center;
  width: 100%;
  max-width: 380px;
  aspect-ratio: 320 / 312;
`

export const StartButton = styled.button`
  position: relative;
  width: 180px;
  height: 180px;
  border: 3px solid #00d68f;
  border-radius: 50%;
  background: transparent;
  color: ${colors.text};
  font: inherit;
  font-size: 22px;
  text-transform: uppercase;
  letter-spacing: 1px;
  cursor: pointer;
  transition: background 0.2s;
  ${still}

  :hover,
  :focus-visible {
    background: rgba(0, 214, 143, 0.18);
    outline: none;
  }

  ::before {
    content: '';
    position: absolute;
    inset: -3px;
    border: 2px solid #00d68f;
    border-radius: 50%;
    pointer-events: none;
    animation: ${pulse} 2s ease-out infinite;
    ${still}
  }
`

export const GaugeSvg = styled.svg`
  position: absolute;
  top: 0;
  width: 100%;
  overflow: visible;

  .track,
  .arc {
    fill: none;
    stroke-width: 22;
  }
  .track {
    stroke: rgba(255, 255, 255, 0.08);
  }
  .arc {
    stroke: url(#speed-arc);
    stroke-dasharray: 100;
    transition: stroke-dashoffset 0.3s ease-out;
    ${still}
  }

  text {
    fill: ${colors.faded};
    font-size: 14px;
    text-anchor: middle;
  }
  .reached {
    fill: ${colors.text};
  }

  .needle {
    fill: url(#speed-needle);
    transform-origin: 160px 160px;
    transition: transform 0.3s ease-out;
    ${still}
  }
`

export const Speed = styled.div`
  position: absolute;
  bottom: 0;
  text-align: center;

  strong {
    display: block;
    font-size: clamp(36px, 12vw, 52px);
    font-weight: 300;
    line-height: 1.1;
    font-variant-numeric: tabular-nums;
  }

  span {
    color: ${colors.faded};
  }
`

export const Curve = styled.svg`
  width: 100%;
  height: 56px;

  .wash {
    fill: #00d68f;
    opacity: 0.18;
  }
  .line {
    fill: none;
    stroke: #00d68f;
    stroke-width: 2;
    stroke-linejoin: round;
    vector-effect: non-scaling-stroke;
  }
  .base {
    stroke: ${colors.line};
    vector-effect: non-scaling-stroke;
  }
`

// As high as the button in it, so that nothing moves when that comes and goes
export const Action = styled.div`
  display: grid;
  place-items: center;
  min-height: 36px;
`

export const Hint = styled.p`
  margin: 0;
  max-width: 420px;
  font-size: 13px;
  text-align: center;
  color: ${colors.faded};
`
