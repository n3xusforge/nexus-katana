import { useEffect, useRef } from "preact/hooks";

/**
 * Modal behaviour (SPEC-021): `Escape` closes, clicking the background
 * closes, the focus enters the form on open (target
 * `[data-autofocus]`, else the first control) and stays trapped in the
 * modal, and the focus restoration hands control back to the original element
 * (the button that opened the modal).
 *
 * `allowClose` lets a sub-state refuse the closing: the folder
 * explorer consumes `Escape` first — via `onEscapeBlocked` the modal
 * stays open, the explorer closes and the focus returns to the
 * Browse button (SPEC-021 contract).
 */
export function useModalDialog(
  onClose: () => void,
  allowClose: () => boolean = () => true,
  onEscapeBlocked?: () => void,
): { overlayRef: (node: HTMLDivElement | null) => void } {
  const overlayRef = useRef<HTMLDivElement | null>(null);
  // Latest closures seen (the mount effect only runs once):
  // the parent callbacks are re-evaluated at every event.
  const callbacks = useRef({ onClose, allowClose, onEscapeBlocked });
  callbacks.current = { onClose, allowClose, onEscapeBlocked };

  useEffect(() => {
    const previous =
      document.activeElement instanceof HTMLElement
        ? document.activeElement
        : null;
    const modal = overlayRef.current;
    const focusables = (): HTMLElement[] =>
      Array.from(
        modal?.querySelectorAll<HTMLElement>(
          "a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex='-1'])",
        ) ?? [],
      ).filter((el) => !(el instanceof HTMLInputElement && el.type === "hidden"));
    // Initial focus: the target marked `[data-autofocus]` (the first field
    // of the form), else the first control.
    const target =
      modal?.querySelector<HTMLElement>("[data-autofocus]") ??
      focusables()[0] ??
      modal;
    target?.focus();
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        if (callbacks.current.allowClose()) {
          callbacks.current.onClose();
        } else {
          callbacks.current.onEscapeBlocked?.();
        }
        return;
      }
      if (event.key !== "Tab") return;
      const items = focusables();
      if (items.length === 0) return;
      const current = document.activeElement as HTMLElement | null;
      const index = current ? items.indexOf(current) : -1;
      event.preventDefault();
      const next = event.shiftKey
        ? items[(index <= 0 ? items.length : index) - 1]
        : items[(index + 1) % items.length];
      next?.focus();
    };
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("keydown", onKey);
      // Restoration: control returns to the original element.
      previous?.focus();
    };
  }, []);

  return {
    overlayRef: (node: HTMLDivElement | null) => {
      overlayRef.current = node;
    },
  };
}
