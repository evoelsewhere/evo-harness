// A short two-note chime for notifications whose kind has Sound on
// (docs/features/notifications/spec.md, FR-23; plan 3.9). Made with Web
// Audio, so the app ships no sound file; at most one every 2 s.

const GAP_MS = 2000;
let last = 0;
let context: AudioContext | null = null;

export function playChime() {
  const now = Date.now();
  if (now - last < GAP_MS) return;
  last = now;
  try {
    context ??= new AudioContext();
    if (context.state === "suspended") void context.resume();
    const start = context.currentTime + 0.01;
    // Two soft sine notes, a fifth apart, each fading out.
    for (const [offset, frequency] of [
      [0, 880],
      [0.12, 1318.5],
    ] as const) {
      const oscillator = context.createOscillator();
      const gain = context.createGain();
      oscillator.type = "sine";
      oscillator.frequency.value = frequency;
      gain.gain.setValueAtTime(0.0001, start + offset);
      gain.gain.exponentialRampToValueAtTime(0.12, start + offset + 0.015);
      gain.gain.exponentialRampToValueAtTime(0.0001, start + offset + 0.35);
      oscillator.connect(gain).connect(context.destination);
      oscillator.start(start + offset);
      oscillator.stop(start + offset + 0.4);
    }
  } catch {
    // No audio device or no Web Audio: notifications stay silent.
  }
}
