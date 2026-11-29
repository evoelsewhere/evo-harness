import type * as React from "react";
import { AppWindowIcon, BellIcon, BrainIcon, CpuIcon, FlaskConicalIcon, GlobeIcon, InfoIcon, KeyRoundIcon, PaletteIcon, ScrollTextIcon, ShieldCheckIcon, SlidersHorizontalIcon, UsersRoundIcon, type LucideIcon } from "lucide-react";
import type { SettingsSection } from "@/stores/ui-store";
import { AppearanceSettings } from "./sections/appearance-settings";
import { ComputerAppsSettings } from "./sections/computer-apps-settings";
import { ExperimentalSettings } from "./sections/experimental-settings";
import { GeneralSettings } from "./sections/general-settings";
import { ProviderSettings } from "./sections/provider-settings";
import { LogsSettings } from "./sections/logs-settings";
import { MatesSettings } from "./sections/mates-settings";
import { MemorySettings } from "./sections/memory-settings";
import { NotificationSettings } from "./sections/notification-settings";
import { SandboxSettings } from "./sections/sandbox-settings";
import { AboutSettings, EngineSettings } from "./sections/system-settings";
import { BrowserSettings } from "./sections/browser-settings";

export interface SettingsPage {
  id: SettingsSection;
  title: string;
  icon: LucideIcon;
  group: "Application" | "System";
  /** Extra words the settings search matches. */
  keywords: string[];
  component: React.ComponentType;
}

export const settingsPages: SettingsPage[] = [
  {
    id: "general",
    title: "General",
    icon: SlidersHorizontalIcon,
    group: "Application",
    keywords: ["startup", "start", "login", "sign in", "boot", "launch", "tray", "menu bar", "notification area", "background", "close", "quit", "sleep", "awake", "power", "terminal", "shell", "integration", "quick entry", "shortcut", "new chat", "box"],
    component: GeneralSettings,
  },
  {
    id: "appearance",
    title: "Appearance",
    icon: PaletteIcon,
    group: "Application",
    keywords: ["theme", "dark", "light", "color", "accent", "font", "typography", "size", "zoom", "motion", "animation", "width", "workspace", "rail", "names", "sidebar"],
    component: AppearanceSettings,
  },
  {
    id: "notifications",
    title: "Notifications",
    icon: BellIcon,
    group: "Application",
    keywords: ["notification", "notifications", "toast", "desktop", "sound", "chime", "do not disturb", "dnd", "quiet", "quiet hours", "mute", "badge", "remind", "reminder", "bundle", "approval", "alert", "test"],
    component: NotificationSettings,
  },
  {
    id: "providers",
    title: "Providers",
    icon: KeyRoundIcon,
    group: "Application",
    keywords: ["provider", "api key", "key", "model", "models", "connect", "openai", "anthropic", "claude", "gemini", "openrouter", "deepseek", "ollama", "base url"],
    component: ProviderSettings,
  },
  {
    id: "memory",
    title: "Memory",
    icon: BrainIcon,
    group: "Application",
    keywords: ["memory", "remember", "forget", "topics", "pause", "reset", "sensitive", "private", "past chats", "search", "history", "index", "indexing", "summary", "model", "incognito"],
    component: MemorySettings,
  },
  {
    id: "computer-apps",
    title: "Computer Apps",
    icon: AppWindowIcon,
    group: "Application",
    keywords: ["computer", "app", "apps", "control", "desktop", "window", "automation", "excel", "word", "allow", "block", "background"],
    component: ComputerAppsSettings,
  },
  {
    id: "browser",
    title: "Browser",
    icon: GlobeIcon,
    group: "Application",
    keywords: ["browser", "built-in", "in-app", "pages", "recent", "history", "chrome", "edge", "extension", "side panel", "tab", "tabs", "web", "bridge", "webbridge", "site", "permissions"],
    component: BrowserSettings,
  },
  {
    id: "engine",
    title: "Engine",
    icon: CpuIcon,
    group: "System",
    keywords: ["restart", "log", "status", "models", "diagnostics"],
    component: EngineSettings,
  },
  {
    id: "sandbox",
    title: "Sandbox",
    icon: ShieldCheckIcon,
    group: "System",
    keywords: ["security", "process", "environment", "env", "variables", "profile", "bashrc", "shell", "timeout", "output", "limit", "deny", "denied", "patterns", ".env", "secrets", "permissions"],
    component: SandboxSettings,
  },
  {
    id: "mates",
    title: "Evo Mates",
    icon: UsersRoundIcon,
    group: "Application",
    keywords: ["mates", "teammates", "channel", "channels", "hand-off", "handoff", "limit"],
    component: MatesSettings,
  },
  {
    id: "experimental",
    title: "Experimental",
    icon: FlaskConicalIcon,
    group: "System",
    keywords: ["experimental", "beta", "preview", "code mode", "code", "program", "javascript", "run_code", "tools"],
    component: ExperimentalSettings,
  },
  {
    id: "logs",
    title: "Data & logs",
    icon: ScrollTextIcon,
    group: "System",
    keywords: ["log", "logs", "debug", "database", "sqlite", "data", "export", "storage", "folder", "errors"],
    component: LogsSettings,
  },
  {
    id: "about",
    title: "About",
    icon: InfoIcon,
    group: "System",
    keywords: ["version", "help", "docs", "issue", "github", "license", "update", "updates", "upgrade", "release", "changelog", "what's new", "automatic", "manual"],
    component: AboutSettings,
  },
];

export const settingsGroups = ["Application", "System"] as const;

export function matchesQuery(page: SettingsPage, query: string): boolean {
  const q = query.trim().toLowerCase();
  if (!q) return true;
  return [page.title, ...page.keywords].some((word) => word.toLowerCase().includes(q));
}
