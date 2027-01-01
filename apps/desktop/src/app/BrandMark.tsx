/**
 * SIGNAL parcel mark: a lime tile with a black isometric cube — top #0B0C0E,
 * left #141619, right #08090B, with the lime tile showing through as seams.
 * Matches the application/tray icon (scripts/gen-icons.ps1); drawn inline, no
 * external assets.
 */
export function BrandMark({ size = 30 }: { size?: number }) {
  return (
    <span className="brand-mark" style={{ width: size, height: size }} aria-hidden="true">
      <svg className="brand-mark__svg" viewBox="0 0 32 32" focusable="false">
        <polygon className="brand-mark__top" points="16,4.9 26.3,10 16,15.2 5.7,10" />
        <polygon className="brand-mark__left" points="5.4,10.47 15.7,15.67 15.7,26.73 5.4,21.63" />
        <polygon className="brand-mark__right" points="16.3,15.67 26.6,10.47 26.6,21.63 16.3,26.73" />
      </svg>
    </span>
  );
}
