import { Avatar } from "./avatar";
import { api } from "./bridge";
import { createDevtools } from "./devtools";

async function boot() {
  const stage = document.querySelector('[data-slot="stage"]')!;
  const panel = document.querySelector('[data-slot="panel"]')!;

  const avatar = new Avatar();
  stage.append(avatar.element);
  const devtools = import.meta.env.DEV ? createDevtools() : undefined;
  if (devtools) panel.append(devtools.element);

  const show = (view: Awaited<ReturnType<typeof api.avatarView>>) => {
    void avatar.show(view);
    devtools?.sync(view.status);
  };
  await api.onAvatarView(show);
  show(await api.avatarView());

  for (const m of await api.modules()) {
    if (m.state !== "running") console.warn(`[clanky] module ${m.id}: ${m.state}${m.reason ? ` (${m.reason})` : ""}`);
  }
}

boot().catch((err) => console.error("[clanky] boot failed", err));
