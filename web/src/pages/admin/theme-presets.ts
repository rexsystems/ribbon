import type { Look } from '@/lib/look';

/** Starting points. Each one resets colors, background and shape, and keeps branding and text. */
export const PRESETS: { name: string; swatch: [bg: string, panel: string, accent: string]; look: Partial<Look> }[] = [
  { name: 'Ribbon', swatch: ['#0b0c0f', '#1a1b21', '#f08a3e'], look: {} },
  { name: 'Midnight', swatch: ['#0a0e1a', '#141b2e', '#5b8cff'], look: { accent: '#5b8cff', hue: 265, tint: 70, fill: 'glow', c1: '#3b6cf6', c2: '#7c5cff', strength: 22, nav: 'floating', side: 'plain', active: 'soft', radius: 11 } },
  { name: 'Aurora', swatch: ['#0a1213', '#122022', '#2dd4a7'], look: { accent: '#2dd4a7', hue: 190, tint: 55, fill: 'glow', c1: '#14b88a', c2: '#3b82f6', strength: 32, animate: true, panels: 78, nav: 'islands', side: 'card', active: 'soft', radius: 13, button: 'glow', icons: 'hugeicons', iconWidth: 1.5 } },
  { name: 'Grape', swatch: ['#110c1a', '#1e162d', '#a77bff'], look: { accent: '#a77bff', hue: 300, tint: 75, fill: 'gradient', c1: '#4c1d95', c2: '#0b0c0f', strength: 40, angle: 160, nav: 'centered', side: 'plain', active: 'fill', button: 'gradient', radius: 10, icons: 'duotone' } },
  { name: 'Rose', swatch: ['#160d10', '#25171b', '#ff6b8b'], look: { accent: '#ff6b8b', hue: 5, tint: 55, fill: 'glow', c1: '#e11d62', c2: '#7c3aed', strength: 20, side: 'card', active: 'soft', radius: 14 } },
  { name: 'Black', swatch: ['#000000', '#0c0c0d', '#ffffff'], look: { accent: '#f2f2f2', depth: -100, border: 'normal', shadow: 'none', radius: 6, active: 'line', side: 'plain' } },
  { name: 'Terminal', swatch: ['#050a06', '#0b140d', '#46d977'], look: { accent: '#46d977', hue: 150, tint: 60, depth: -60, font: 'mono', radius: 0, shadow: 'none', button: 'outline', density: 'compact', pattern: 'lines', patternSize: 14, patternStrength: 12, angle: 0, active: 'line', term: 'matrix', icons: 'pixel' } },
  { name: 'Blueprint', swatch: ['#0b1626', '#12213a', '#6cc4ff'], look: { accent: '#6cc4ff', hue: 252, tint: 100, depth: 20, pattern: 'grid', patternSize: 28, patternStrength: 32, border: 'strong', shadow: 'none', radius: 4, nav: 'rail' } },
  { name: 'Sand', swatch: ['#f6f1e7', '#fffdf8', '#b4612a'], look: { accent: '#b4612a', hue: 80, tint: 65, mode: 'light', font: 'humanist', radius: 12, shadow: 'soft', side: 'plain', active: 'soft' } },
  { name: 'Paper', swatch: ['#f4f5f7', '#ffffff', '#2f5bea'], look: { accent: '#2f5bea', hue: 265, tint: 30, mode: 'light', nav: 'floating', side: 'plain', active: 'fill', radius: 10, shadow: 'strong', border: 'none' } },
];

export const ACCENTS = ['#f08a3e', '#f2b84b', '#ff6b6b', '#ff6b8b', '#d76bff', '#a77bff', '#5b8cff', '#38bdf8', '#2dd4a7', '#46d977', '#a3d944', '#e8e6e1'];
