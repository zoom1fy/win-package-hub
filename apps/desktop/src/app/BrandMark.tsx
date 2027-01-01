/**
 * SIGNAL application mark: a rounded accent tile with the win-package-hub "W" stroke and a small
 * signal dot. Drawn inline (no external assets) and driven by tokens in both themes.
 */
export function BrandMark({ size = 30 }: { size?: number }) {
  return (
    <span className="brand-mark" style={{ width: size, height: size }} aria-hidden="true">
      <svg className="brand-mark__svg" viewBox="0 0 32 32" fill="none" focusable="false">
        <path
          className="brand-mark__w"
          d="M7 11.5 10.4 21 16 13.6 21.6 21 25 11.5"
          stroke="currentColor"
          strokeWidth="2.6"
          strokeLinecap="round"
          strokeLinejoin="round"
        />
        <circle className="brand-mark__signal" cx="25.3" cy="7.8" r="1.7" />
      </svg>
    </span>
  );
}
