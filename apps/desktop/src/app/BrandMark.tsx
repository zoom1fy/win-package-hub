import { Icon } from "../components/Icon";

/** Application mark used in the sidebar and on bootstrap screens. */
export function BrandMark({ size = 30 }: { size?: number }) {
  return (
    <span className="brand-mark" style={{ width: size, height: size }} aria-hidden="true">
      <Icon name="package" size={Math.round(size * 0.62)} strokeWidth={2} />
    </span>
  );
}
