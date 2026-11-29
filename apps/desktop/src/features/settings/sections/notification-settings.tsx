import * as React from "react";
import { BellIcon, BellRingIcon, ChevronDownIcon, MoonIcon } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Input } from "@/components/ui/input";
import { Switch } from "@/components/ui/switch";
import { DndMenu, useQuietState } from "@/features/notifications/notification-center";
import { notify } from "@/features/notifications/notify";
import { dndWords, KIND_LABELS, KINDS, type Channels, type NotificationKind } from "@/features/notifications/policy";
import { useNotificationPrefs } from "@/stores/notification-prefs-store";
import { useNotificationStore } from "@/stores/notification-store";
import { SettingsGroup, SettingsHeader, SettingsRow } from "../settings-controls";

// Settings → Notifications (docs/features/notifications/spec.md, FR-13 –
// FR-25): how each kind of event reaches the person (Toast, Desktop, Sound),
// the smart options, Do not disturb and quiet hours, content, the badge,
// muted sources and a test. One record shared by every window and the shell
// (`notification-prefs-store.ts`); a change applies at once.

/** A compact picker: a button showing the choice, a menu of the others. */
function Choice<T extends string | number>({
  value,
  options,
  onChange,
  label,
}: {
  value: T;
  options: { value: T; label: string }[];
  onChange(value: T): void;
  label: string;
}) {
  const current = options.find((option) => option.value === value) ?? options[0];
  return (
    <DropdownMenu>
      <DropdownMenuTrigger render={<Button variant="outline" size="sm" aria-label={label} className="min-w-28 justify-between gap-2" />}>
        {current.label}
        <ChevronDownIcon className="size-3.5 opacity-60" />
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" className="w-44">
        <DropdownMenuRadioGroup value={String(value)} onValueChange={(next) => onChange(options.find((o) => String(o.value) === next)!.value)}>
          {options.map((option) => (
            <DropdownMenuRadioItem key={String(option.value)} value={String(option.value)} closeOnClick>
              {option.label}
            </DropdownMenuRadioItem>
          ))}
        </DropdownMenuRadioGroup>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

const CHANNELS: { key: keyof Channels; label: string; hint: string }[] = [
  { key: "toast", label: "Toast", hint: "In Evo" },
  { key: "desktop", label: "Desktop", hint: "Other apps" },
  { key: "sound", label: "Sound", hint: "A chime" },
];

/** One row per kind, a checkbox per channel (FR-13, FR-16). */
function KindGrid() {
  const kinds = useNotificationPrefs((s) => s.prefs.kinds);
  const update = useNotificationPrefs((s) => s.update);
  const set = (kind: NotificationKind, key: keyof Channels, on: boolean) =>
    update((prefs) => ({ kinds: { ...prefs.kinds, [kind]: { ...prefs.kinds[kind], [key]: on } } }));
  return (
    <div role="table" aria-label="How each kind of notification reaches you" className="mt-2 overflow-hidden rounded-xl shadow-border">
      <div role="row" className="grid grid-cols-[minmax(0,1fr)_repeat(3,5.5rem)] items-end gap-2 border-b bg-muted/40 px-4 py-2 text-xs text-muted-foreground dark:bg-accent/20">
        <span role="columnheader">Event</span>
        {CHANNELS.map((channel) => (
          <span key={channel.key} role="columnheader" className="flex flex-col items-center leading-4">
            <span className="font-medium text-foreground">{channel.label}</span>
            <span className="text-[11px]">{channel.hint}</span>
          </span>
        ))}
      </div>
      <div className="divide-y">
        {KINDS.map((kind) => (
          <div key={kind} role="row" className="grid grid-cols-[minmax(0,1fr)_repeat(3,5.5rem)] items-center gap-2 px-4 py-2.5">
            <span role="rowheader" className="min-w-0">
              <span className="block text-sm">{KIND_LABELS[kind].title}</span>
              <span className="block truncate text-xs text-muted-foreground">{KIND_LABELS[kind].hint}</span>
            </span>
            {CHANNELS.map((channel) => (
              <span key={channel.key} role="cell" className="flex justify-center">
                <Checkbox
                  aria-label={`${KIND_LABELS[kind].title}: ${channel.label}`}
                  checked={kinds[kind][channel.key]}
                  onCheckedChange={(on) => set(kind, channel.key, Boolean(on))}
                />
              </span>
            ))}
          </div>
        ))}
      </div>
    </div>
  );
}

const LONG_RUN = [
  { value: 0, label: "Every reply" },
  { value: 10, label: "10 seconds" },
  { value: 30, label: "30 seconds" },
  { value: 60, label: "1 minute" },
  { value: 120, label: "2 minutes" },
  { value: 300, label: "5 minutes" },
];

const REMIND = [
  { value: 0, label: "Never" },
  { value: 2, label: "2 minutes" },
  { value: 5, label: "5 minutes" },
  { value: 10, label: "10 minutes" },
  { value: 15, label: "15 minutes" },
];

/** Sources seen in the bell, and any muted; each can be muted (FR-13). */
function MutedSources() {
  const muted = useNotificationPrefs((s) => s.prefs.mutedSources);
  const update = useNotificationPrefs((s) => s.update);
  const seen = useNotificationStore((s) => [...new Set(s.notifications.map((n) => n.source))].sort().join("\n"));
  const sources = [...new Set([...(seen ? seen.split("\n") : []), ...muted])].filter((source) => source !== "test").sort();
  if (sources.length === 0)
    return <p className="py-3.5 text-[13px] text-muted-foreground">Sources show here once they have notified you.</p>;
  return (
    <>
      {sources.map((source) => (
        <SettingsRow
          key={source}
          label={<span className="capitalize">{source}</span>}
          control={
            <Switch
              aria-label={`Notifications from ${source}`}
              checked={!muted.includes(source)}
              onCheckedChange={(on) =>
                update((prefs) => ({
                  mutedSources: on ? prefs.mutedSources.filter((m) => m !== source) : [...new Set([...prefs.mutedSources, source])],
                }))
              }
            />
          }
        />
      ))}
    </>
  );
}

/** Send one notification of a kind through the same rules: a toast now, a desktop one 5 s later (FR-25). */
function TestNotification() {
  const [kind, setKind] = React.useState<NotificationKind>("needs-you");
  const [sent, setSent] = React.useState(false);
  const send = () => {
    const raise = (toast: boolean) =>
      notify({
        source: "test",
        kind,
        level: kind === "problem" ? "error" : kind === "needs-you" ? "warning" : "info",
        title: `Test: ${KIND_LABELS[kind].title}`,
        body: "This is how this kind of notification reaches you.",
        key: "test:notification",
        toast,
      });
    raise(true);
    setSent(true);
    // Switch to another app now to see the desktop notification.
    window.setTimeout(() => {
      raise(false);
      setSent(false);
    }, 5000);
  };
  return (
    <SettingsRow
      label="Send a test notification"
      description="A toast now, and a desktop notification 5 seconds later if you switch to another app."
      control={
        <div className="flex items-center gap-2">
          <Choice<NotificationKind> label="Kind to test" value={kind} options={KINDS.map((k) => ({ value: k, label: KIND_LABELS[k].title }))} onChange={setKind} />
          <Button size="sm" onClick={send} disabled={sent} className="gap-1.5">
            <BellRingIcon className="size-3.5" />
            {sent ? "Sent" : "Send"}
          </Button>
        </div>
      }
    />
  );
}

export function NotificationSettings() {
  const prefs = useNotificationPrefs((s) => s.prefs);
  const update = useNotificationPrefs((s) => s.update);
  const { dnd, quiet } = useQuietState();
  return (
    <div className="flex flex-col gap-8">
      <SettingsHeader
        icon={BellIcon}
        title="Notifications"
        description="Choose how finished runs, approvals and problems reach you. The bell keeps everything, whatever you choose here."
      />

      <SettingsGroup
        title="What reaches you"
        description="Toasts show while you are in Evo; desktop notifications when you are in another app."
      >
        <KindGrid />
      </SettingsGroup>

      <SettingsGroup title="Smart" description="Fewer, better-timed interruptions.">
        <SettingsRow
          label="Ping for replies after"
          description="A quick reply you watched never pings. Longer runs, or ones you left, do."
          control={<Choice label="Ping for replies after" value={prefs.longRunSeconds} options={LONG_RUN} onChange={(longRunSeconds) => update({ longRunSeconds })} />}
        />
        <SettingsRow
          label="Bundle bursts"
          description="Several desktop notifications within a minute arrive as one; toasts of one kind merge."
          control={<Switch aria-label="Bundle bursts" checked={prefs.bundle} onCheckedChange={(bundle) => update({ bundle })} />}
        />
        <SettingsRow
          label="Remind me about waiting approvals"
          description="An approval or question you have not answered notifies once more."
          control={<Choice label="Remind after" value={prefs.remindMinutes} options={REMIND} onChange={(remindMinutes) => update({ remindMinutes })} />}
        />
      </SettingsGroup>

      <SettingsGroup title="Quiet" description="Silence toasts, desktop notifications and sounds for a while. The bell still records.">
        <SettingsRow
          label="Do not disturb"
          description={dnd && prefs.dndUntil !== null ? `On ${dndWords(prefs.dndUntil)}.` : "Off."}
          control={
            <DndMenu
              trigger={
                <Button variant="outline" size="sm" className="gap-1.5">
                  <MoonIcon className="size-3.5" />
                  {dnd ? "Change" : "Turn on"}
                  <ChevronDownIcon className="size-3.5 opacity-60" />
                </Button>
              }
            />
          }
        />
        <SettingsRow
          label="Quiet hours"
          description={prefs.quiet.on ? (quiet ? "Quiet now." : "Every day in this span.") : "Every day, in a span you choose."}
          control={<Switch aria-label="Quiet hours" checked={prefs.quiet.on} onCheckedChange={(on) => update((p) => ({ quiet: { ...p.quiet, on } }))} />}
        >
          {prefs.quiet.on && (
            <div className="flex items-center gap-2 text-[13px] text-muted-foreground">
              From
              <Input
                type="time"
                aria-label="Quiet hours start"
                value={prefs.quiet.from}
                onChange={(e) => e.target.value && update((p) => ({ quiet: { ...p.quiet, from: e.target.value } }))}
                className="h-8 w-32"
              />
              to
              <Input
                type="time"
                aria-label="Quiet hours end"
                value={prefs.quiet.to}
                onChange={(e) => e.target.value && update((p) => ({ quiet: { ...p.quiet, to: e.target.value } }))}
                className="h-8 w-32"
              />
            </div>
          )}
        </SettingsRow>
        <SettingsRow
          label="Let approvals and questions through"
          description="What needs you still notifies during quiet hours and Do not disturb."
          control={<Switch aria-label="Let approvals and questions through" checked={prefs.urgentThrough} onCheckedChange={(urgentThrough) => update({ urgentThrough })} />}
        />
      </SettingsGroup>

      <SettingsGroup title="Content and badge">
        <SettingsRow
          label="Hide content in desktop notifications"
          description="Desktop notifications name the event and the chat only, not the reply or the command. Incognito chats never show content."
          control={<Switch aria-label="Hide content in desktop notifications" checked={prefs.hideContent} onCheckedChange={(hideContent) => update({ hideContent })} />}
        />
        <SettingsRow
          label="Badge on the taskbar icon"
          description="The number of chats waiting for your approval or answer."
          control={<Switch aria-label="Badge on the taskbar icon" checked={prefs.badge} onCheckedChange={(badge) => update({ badge })} />}
        />
      </SettingsGroup>

      <SettingsGroup title="Sources" description="Turn a source off to keep its notifications in the bell only.">
        <MutedSources />
      </SettingsGroup>

      <SettingsGroup title="Test">
        <TestNotification />
      </SettingsGroup>
    </div>
  );
}
