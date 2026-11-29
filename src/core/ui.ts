/**
 * UI-host: modules hangen hun DOM in benoemde slots van index.html.
 * Een slot dat (nog) niet bestaat, wordt overgeslagen zodat een module ook zonder UI kan draaien.
 */
export type SlotName = "stage" | "panel";

export interface UiHost {
  mount(slot: SlotName, element: HTMLElement): () => void;
}

export function domUiHost(root: ParentNode = document): UiHost {
  return {
    mount(slot, element) {
      const target = root.querySelector(`[data-slot="${slot}"]`);
      if (!target) return () => {};
      target.appendChild(element);
      return () => element.remove();
    },
  };
}

export const headlessUiHost: UiHost = { mount: () => () => {} };
