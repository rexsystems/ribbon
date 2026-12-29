import { options } from 'preact';

// Preact 11 stopped adding "px" to numeric style values, so `style={{ width: 32 }}`
// is silently dropped by the browser. Put the unit back for every property that
// takes a length, as Preact 10 and React do.
const UNITLESS = /^(?:animationIterationCount|aspectRatio|columnCount|columns|fillOpacity|flex|flexGrow|flexShrink|floodOpacity|fontWeight|gridArea|gridColumn|gridColumnEnd|gridColumnStart|gridRow|gridRowEnd|gridRowStart|lineClamp|lineHeight|opacity|order|orphans|scale|stopOpacity|strokeDasharray|strokeDashoffset|strokeMiterlimit|strokeOpacity|strokeWidth|tabSize|widows|zIndex|zoom|--.*)$/;

export function withPx(style: Record<string, unknown>): Record<string, unknown> {
  let out: Record<string, unknown> | null = null;
  for (const k in style) {
    const v = style[k];
    if (typeof v === 'number' && v !== 0 && !UNITLESS.test(k)) {
      out ??= { ...style };
      out[k] = `${v}px`;
    }
  }
  return out ?? style;
}

const prev = options.vnode;
options.vnode = (vnode) => {
  const props = vnode.props as { style?: unknown } | null;
  if (props && typeof vnode.type === 'string' && props.style && typeof props.style === 'object') {
    props.style = withPx(props.style as Record<string, unknown>);
  }
  if (prev) prev(vnode);
};
