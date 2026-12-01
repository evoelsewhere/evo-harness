// A picture on this computer shown in a reply (Evo Harness's sent files,
// Evo Mates' messages): read through the shell as a data URL (`fs_read_file`;
// the window's content policy loads no remote pictures), drawn as a
// preview, and shown full size over the window on a click.

import * as React from "react";
import { invoke } from "@tauri-apps/api/core";
import { Dialog, DialogContent, DialogTitle } from "@/components/ui/dialog";
import { baseName } from "@/lib/format";
import { cn } from "@/lib/utils";

type Read = { kind: "image"; dataUrl: string } | { kind: string };

/** A path to a picture the window can show, by its extension. */
export function isPictureFile(path: string): boolean {
  return /\.(png|jpe?g|gif|webp|bmp|svg|avif)$/i.test(path.trim());
}

/** A local picture as a data URL, or `null` while it loads or when it cannot be read (gone, too large, not a picture). */
export function usePicture(path: string | null): string | null {
  const [url, setUrl] = React.useState<string | null>(null);
  React.useEffect(() => {
    setUrl(null);
    if (!path) return;
    let gone = false;
    void invoke<Read>("fs_read_file", { path })
      .then((read) => !gone && setUrl(read.kind === "image" && "dataUrl" in read ? read.dataUrl : null))
      .catch(() => !gone && setUrl(null));
    return () => {
      gone = true;
    };
  }, [path]);
  return url;
}

/** A picture full size, over the window. */
export function PictureViewer({ src, name, onClose }: { src: string | null; name: string; onClose(): void }) {
  return (
    <Dialog open={src !== null} onOpenChange={(open) => !open && onClose()}>
      <DialogContent className="flex max-h-[90vh] w-auto max-w-[90vw] items-center justify-center p-2 sm:max-w-[90vw]">
        <DialogTitle className="sr-only">{name}</DialogTitle>
        {src && <img src={src} alt={name} className="max-h-[84vh] max-w-full rounded-lg object-contain" />}
      </DialogContent>
    </Dialog>
  );
}

/**
 * A preview of a picture given as a data URL or a local path, at most
 * `size` px high; a click shows it full size. While it loads, or when it
 * cannot be read, `fallback` shows instead (nothing by default).
 */
export function LocalPicture({
  src,
  path,
  size = 160,
  fallback = null,
  className,
}: {
  src?: string;
  path?: string;
  size?: number;
  fallback?: React.ReactNode;
  className?: string;
}) {
  const loaded = usePicture(src ? null : (path ?? null));
  const url = src ?? loaded;
  const [open, setOpen] = React.useState(false);
  const name = path ? baseName(path) : "Picture";
  if (!url) return <>{fallback}</>;
  return (
    <>
      <button type="button" onClick={() => setOpen(true)} aria-label={`Open ${name}`} className={cn("overflow-hidden rounded-xl", className)}>
        <img src={url} alt={name} style={{ maxHeight: size, maxWidth: size * 1.5 }} className="block object-cover" />
      </button>
      <PictureViewer src={open ? url : null} name={name} onClose={() => setOpen(false)} />
    </>
  );
}
