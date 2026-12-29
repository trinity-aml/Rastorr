import styled, { css } from 'styled-components'

export const Card = styled.figure`
  ${({ theme: { speedChart: colors } }) => css`
    margin: 30px 0 0;
    padding: 15px;
    border-radius: 5px;
    background: ${colors.surface};
    color: ${colors.text};

    figcaption {
      display: flex;
      flex-wrap: wrap;
      gap: 5px 20px;
      margin-bottom: 10px;
    }

    svg {
      display: block;
      overflow: visible;
    }

    text {
      font-size: 11px;
      fill: ${colors.secondaryText};
    }

    .grid {
      stroke: ${colors.grid};
    }
    .crosshair {
      stroke: ${colors.secondaryText};
    }
    .bitrate {
      stroke: ${colors.secondaryText};
      stroke-width: 1.5;
      stroke-dasharray: 6 4;
    }
    /* readable over the lines */
    .bitrate-name {
      stroke: ${colors.surface};
      stroke-width: 3px;
      paint-order: stroke;
    }

    .line {
      fill: none;
      stroke-width: 2;
      stroke-linejoin: round;
      stroke-linecap: round;
    }
    .dot {
      stroke: ${colors.surface};
      stroke-width: 2;
    }
    .down {
      stroke: ${colors.down};
    }
    .up {
      stroke: ${colors.up};
    }
    .wash,
    .dot-down {
      fill: ${colors.down};
    }
    .wash {
      opacity: 0.1;
    }
    .dot-up {
      fill: ${colors.up};
    }
  `}
`

export const LineKey = styled.span`
  display: inline-block;
  width: 14px;
  height: 2px;
  margin-right: 6px;
  vertical-align: middle;
  background: ${({ theme, line }) => theme.speedChart[line]};
`

export const Plot = styled.div`
  position: relative;
  touch-action: pan-y;
`

export const Tooltip = styled.div`
  ${({ theme: { speedChart: colors } }) => css`
    position: absolute;
    top: 0;
    padding: 6px 10px;
    border: 1px solid ${colors.grid};
    border-radius: 5px;
    background: ${colors.surface};
    font-size: 13px;
    white-space: nowrap;
    pointer-events: none;
    z-index: 1;
  `}
`
