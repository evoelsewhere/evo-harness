// What clicking a notification does: go to its target and mark it read. And
// what its buttons do: run a command a feature registered (FR-14), including
// Allow / Deny / Answer on an approval or a question the shell announced.

import { openLink } from "@/features/shell/app-commands";
import type { PermissionRequest } from "@/features/chat/transcript";
import { useEngineStore } from "@/stores/engine-store";
import { useNotificationStore, type AppNotification, type NotificationAction } from "@/stores/notification-store";
import { useSessionStore } from "@/stores/session-store";
import { useUiStore } from "@/stores/ui-store";
import { provideEntryActions, type ShellBellEntry } from "./notify";

export function openNotification(notification: AppNotification) {
  const store = useNotificationStore.getState();
  store.markRead(notification.id);
  store.dismissToast(notification.id);
  const target = notification.target;
  if (!target) return;
  const ui = useUiStore.getState();
  switch (target.type) {
    case "session":
      if (ui.settingsOpen) ui.closeSettings();
      if (useSessionStore.getState().sessions.some((s) => s.id === target.id)) {
        void useEngineStore.getState().selectSession(target.id);
      }
      break;
    case "panel":
      if (ui.settingsOpen) ui.closeSettings();
      ui.openPanel(target.id);
      break;
    case "settings":
      ui.openSettings(target.section);
      break;
    case "customize":
      ui.openCustomize(target.section);
      break;
    case "url":
      openLink(target.href);
      break;
  }
}

const commands = new Map<string, () => void>();

/** Let notifications carry a button that runs `run` ("updates.install", …). */
export function registerNotificationCommand(command: string, run: () => void) {
  commands.set(command, run);
}

/**
 * Commands that take an argument: `name:argument`. `available` hides the
 * button once it can do nothing (an approval answered elsewhere).
 */
const families = new Map<string, { run(argument: string): void; available(argument: string): boolean }>();

export function registerNotificationFamily(name: string, run: (argument: string) => void, available: (argument: string) => boolean = () => true) {
  families.set(name, { run, available });
}

function family(command: string) {
  const at = command.indexOf(":");
  if (at === -1) return undefined;
  const handler = families.get(command.slice(0, at));
  return handler && { ...handler, argument: command.slice(at + 1) };
}

/** The buttons this app version can run now; others (a removed command, an answered approval) are hidden. */
export const runnableActions = (notification: AppNotification) =>
  (notification.actions ?? []).filter((action) => {
    if (commands.has(action.command)) return true;
    const handler = family(action.command);
    return !!handler && handler.available(handler.argument);
  });

export function runNotificationAction(notification: AppNotification, action: NotificationAction) {
  const store = useNotificationStore.getState();
  store.markRead(notification.id);
  store.dismissToast(notification.id);
  const exact = commands.get(action.command);
  if (exact) return exact();
  const handler = family(action.command);
  handler?.run(handler.argument);
}

// ── Approvals and questions from a notification (notifications FR-14) ───────

/** The request still waiting in this window's runtime of `chat`. */
function pending(chat: string, requestId: string): PermissionRequest | undefined {
  return useEngineStore.getState().runtimes[chat]?.transcript.permissions?.find((p) => p.requestId === requestId);
}

const DENY = /^(deny|reject|no|don't|do not|cancel|skip)/i;

/** The allow and deny options of an approval, by index. */
function allowDeny(permission: PermissionRequest): [number, number] | null {
  const deny = permission.options.findIndex((option) => DENY.test(option.title.trim()));
  const allow = permission.options.findIndex((option, index) => index !== deny && !DENY.test(option.title.trim()));
  return allow === -1 || deny === -1 ? null : [allow, deny];
}

function openChat(chat: string) {
  const ui = useUiStore.getState();
  if (ui.settingsOpen) ui.closeSettings();
  if (useSessionStore.getState().sessions.some((s) => s.id === chat)) void useEngineStore.getState().selectSession(chat);
}

registerNotificationFamily("chat.open", openChat);

// `approval.answer:<chat>:<requestId>:<index>`
registerNotificationFamily(
  "approval.answer",
  (argument) => {
    const [chat, requestId, index] = argument.split(":");
    const permission = pending(chat, requestId);
    const option = permission?.options[Number(index)];
    if (!permission || !option) return openChat(chat);
    void useEngineStore.getState().answerPermission(requestId, option, Number(index), chat);
  },
  (argument) => {
    const [chat, requestId] = argument.split(":");
    return !!pending(chat, requestId);
  },
);

provideEntryActions((entry: ShellBellEntry) => {
  if (entry.kind !== "needs-you" || !entry.chat) return undefined;
  const open = [{ label: entry.requestId ? "Answer" : "Open", command: `chat.open:${entry.chat}` }];
  const permission = entry.requestId ? pending(entry.chat, entry.requestId) : undefined;
  // A question, a secret, or a request this window does not run: open the chat.
  if (!permission || permission.questions?.length || permission.secret) return open;
  const pair = allowDeny(permission);
  if (!pair) return open;
  return pair.map((index) => ({
    label: permission.options[index].title,
    command: `approval.answer:${entry.chat}:${permission.requestId}:${index}`,
  }));
});
