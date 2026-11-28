import React, { useCallback, useRef, useState } from "react";
import { ImagePlus, Loader2 } from "lucide-react";
import { Button } from "./Button";
import { Modal } from "./Modal";
import { Paragraph } from "./Paragraph";
import { Textarea } from "./Textarea";
import { cn } from "~/lib/utils";

export interface UploadedProjectImage {
  id: string;
  ulid: string;
  original_filename?: string;
  width?: number;
  height?: number;
  format: string;
  url: string;
}

/** Upload an image attachment to `/api/v1/projects/{project}/images`. */
export async function uploadProjectImage(
  projectId: string,
  file: File
): Promise<UploadedProjectImage> {
  const fd = new FormData();
  fd.append("file", file);

  const res = await fetch(
    `/api/v1/projects/${encodeURIComponent(projectId)}/images`,
    {
      method: "POST",
      credentials: "include",
      body: fd,
    }
  );

  if (!res.ok) {
    let msg = `Image upload failed (HTTP ${res.status})`;
    try {
      const body = (await res.json()) as Record<string, unknown>;
      if (body.error && typeof body.error === "object") {
        const nested = (body.error as Record<string, unknown>).message;
        if (typeof nested === "string") msg = nested;
      } else if (typeof body.error === "string") {
        msg = body.error;
      } else if (typeof body.message === "string") {
        msg = body.message;
      }
    } catch {
      /* ignore */
    }
    throw new Error(msg);
  }

  return (await res.json()) as UploadedProjectImage;
}

type DescriptionSegment =
  | { kind: "text"; text: string }
  | { kind: "image"; alt: string; src: string };

const MARKDOWN_IMAGE_RE = /!\[([^\]]*)\]\(([^)\s]+)\)/g;

function isSafeImageSrc(src: string): boolean {
  return (
    src.startsWith("/api/v1/projects/") ||
    src.startsWith("/api/v1/static/") ||
    src.startsWith("https://") ||
    src.startsWith("http://")
  );
}

function toLargeImageUrl(src: string): string {
  if (!src.startsWith("/api/v1/projects/")) return src;
  const [pathname, query = ""] = src.split("?");
  const params = new URLSearchParams(query);
  params.set("size", "large");
  return `${pathname}?${params.toString()}`;
}

function parseDescriptionSegments(content: string): DescriptionSegment[] {
  const segments: DescriptionSegment[] = [];
  let lastIndex = 0;

  for (const match of content.matchAll(MARKDOWN_IMAGE_RE)) {
    const idx = match.index ?? 0;
    const full = match[0];
    const alt = match[1] ?? "";
    const src = match[2] ?? "";

    if (idx > lastIndex) {
      segments.push({ kind: "text", text: content.slice(lastIndex, idx) });
    }

    if (isSafeImageSrc(src)) {
      segments.push({ kind: "image", alt: alt || "Attachment", src });
    } else {
      segments.push({ kind: "text", text: full });
    }

    lastIndex = idx + full.length;
  }

  if (lastIndex < content.length) {
    segments.push({ kind: "text", text: content.slice(lastIndex) });
  }

  return segments;
}

export interface TicketDescriptionViewProps {
  value: string | null | undefined;
  className?: string;
}

/**
 * Renders ticket description text and inline Markdown image embeds (`![alt](url)`),
 * opening full-size (`?size=large`) WebP previews in a theme-aware Modal when clicked.
 */
export function TicketDescriptionView({
  value,
  className,
}: TicketDescriptionViewProps) {
  const [lightbox, setLightbox] = useState<{ alt: string; src: string } | null>(
    null
  );

  if (!value || !value.trim()) return null;

  const segments = parseDescriptionSegments(value);

  return (
    <>
      <div
        className={cn("grid gap-3 text-sm text-gray-900 dark:text-gray-100", className)}
        data-testid="ticket-description-view"
      >
        {segments.map((seg, idx) => {
          if (seg.kind === "text") {
            const trimmed = seg.text.replace(/^\n+|\n+$/g, "");
            if (!trimmed) return null;
            return (
              <Paragraph key={idx} className="whitespace-pre-wrap">
                {trimmed}
              </Paragraph>
            );
          }

          return (
            <div key={idx} className="my-1">
              <Button
                type="button"
                variant="ghost"
                onClick={() =>
                  setLightbox({ alt: seg.alt, src: toLargeImageUrl(seg.src) })
                }
                title="View full-size image"
                className="h-auto p-0 hover:bg-transparent"
                data-testid={`ticket-inline-image-${idx}`}
              >
                <img
                  src={seg.src}
                  alt={seg.alt}
                  loading="lazy"
                  className="max-h-96 w-auto max-w-full rounded-(--radius-component) border border-gray-200 bg-gray-50 object-contain dark:border-gray-700 dark:bg-gray-900"
                />
              </Button>
            </div>
          );
        })}
      </div>

      <Modal.Root
        open={lightbox !== null}
        onOpenChange={(open) => {
          if (!open) setLightbox(null);
        }}
      >
        <Modal.Content className="sm:max-w-4xl">
          <Modal.Header>
            <Modal.Title>{lightbox?.alt || "Image preview"}</Modal.Title>
            <Modal.Description>WebP project attachment</Modal.Description>
          </Modal.Header>
          <div className="flex items-center justify-center overflow-auto p-4 bg-gray-50 dark:bg-gray-950">
            {lightbox && (
              <img
                src={lightbox.src}
                alt={lightbox.alt}
                className="max-h-[72vh] w-auto max-w-full rounded-(--radius-component) object-contain"
                data-testid="ticket-image-lightbox"
              />
            )}
          </div>
        </Modal.Content>
      </Modal.Root>
    </>
  );
}

export interface TicketDescriptionEditorProps {
  project: string;
  value: string;
  onChange: (next: string) => void;
  rows?: number;
  disabled?: boolean;
}

/**
 * Ticket description editor supporting Markdown image attachments (`POST /api/v1/projects/{project}/images`)
 * via button picker, drag-and-drop, or clipboard paste, plus a Write / Preview toggle.
 */
export function TicketDescriptionEditor({
  project,
  value,
  onChange,
  rows = 5,
  disabled = false,
}: TicketDescriptionEditorProps) {
  const [mode, setMode] = useState<"write" | "preview">("write");
  const [uploading, setUploading] = useState(false);
  const [dragging, setDragging] = useState(false);
  const [uploadError, setUploadError] = useState("");
  const textareaRef = useRef<HTMLTextAreaElement>(null);
  const fileInputRef = useRef<HTMLInputElement>(null);
  const valueRef = useRef(value);
  valueRef.current = value;

  const insertAtCursor = useCallback(
    (snippet: string) => {
      const el = textareaRef.current;
      const current = valueRef.current;
      if (!el) {
        const prefix = current && !current.endsWith("\n") ? "\n" : "";
        onChange(`${current}${prefix}${snippet}\n`);
        return;
      }

      const start = el.selectionStart ?? current.length;
      const end = el.selectionEnd ?? current.length;
      const before = current.slice(0, start);
      const after = current.slice(end);
      const needsLeadingNewline = before.length > 0 && !before.endsWith("\n");
      const needsTrailingNewline = after.length > 0 && !after.startsWith("\n");
      const inserted = `${needsLeadingNewline ? "\n" : ""}${snippet}${
        needsTrailingNewline ? "\n" : ""
      }`;
      const next = `${before}${inserted}${after}`;
      onChange(next);

      requestAnimationFrame(() => {
        el.focus();
        const cursor = before.length + inserted.length;
        el.setSelectionRange(cursor, cursor);
      });
    },
    [onChange]
  );

  const handleFiles = useCallback(
    async (files: FileList | File[]) => {
      const imageFiles = Array.from(files).filter((f) =>
        f.type.startsWith("image/")
      );
      if (imageFiles.length === 0) return;

      setUploading(true);
      setUploadError("");
      try {
        for (const file of imageFiles) {
          const uploaded = await uploadProjectImage(project, file);
          const alt = (uploaded.original_filename || file.name || "image")
            .replace(/[\[\]]/g, "")
            .trim();
          insertAtCursor(`![${alt}](${uploaded.url}?size=preview)`);
        }
      } catch (err) {
        setUploadError(
          err instanceof Error ? err.message : "Failed to upload image"
        );
      } finally {
        setUploading(false);
      }
    },
    [project, insertAtCursor]
  );

  return (
    <div className="grid gap-2 w-full">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <span className="text-sm">Description</span>
        <div className="flex items-center gap-1.5">
          <Button
            type="button"
            size="sm"
            variant={mode === "write" ? "secondary" : "ghost"}
            onClick={() => setMode("write")}
            data-testid="ticket-description-write"
          >
            Write
          </Button>
          <Button
            type="button"
            size="sm"
            variant={mode === "preview" ? "secondary" : "ghost"}
            onClick={() => setMode("preview")}
            data-testid="ticket-description-preview"
          >
            Preview
          </Button>
          <Button
            type="button"
            size="sm"
            variant="outline"
            disabled={disabled || uploading}
            onClick={() => fileInputRef.current?.click()}
            title="Upload image (JPEG, PNG, or WebP)"
            data-testid="ticket-attach-image"
          >
            {uploading ? (
              <>
                <Loader2 className="w-3.5 h-3.5 mr-1.5 animate-spin" />
                Uploading…
              </>
            ) : (
              <>
                <ImagePlus className="w-3.5 h-3.5 mr-1.5" />
                Attach image
              </>
            )}
          </Button>
          <input
            ref={fileInputRef}
            type="file"
            accept="image/jpeg,image/png,image/webp"
            multiple
            className="hidden"
            data-testid="ticket-image-file-input"
            onChange={(e) => {
              if (e.target.files && e.target.files.length > 0) {
                void handleFiles(e.target.files);
              }
              e.target.value = "";
            }}
          />
        </div>
      </div>

      {mode === "write" ? (
        <div
          onDragOver={(e) => {
            if (e.dataTransfer.types.includes("Files")) {
              e.preventDefault();
              setDragging(true);
            }
          }}
          onDragLeave={() => setDragging(false)}
          onDrop={(e) => {
            if (e.dataTransfer.files && e.dataTransfer.files.length > 0) {
              e.preventDefault();
              setDragging(false);
              void handleFiles(e.dataTransfer.files);
            }
          }}
          className={cn(
            "rounded-(--radius-component) transition-colors",
            dragging && "ring-2 ring-primary-500"
          )}
        >
          <Textarea
            ref={textareaRef}
            rows={rows}
            disabled={disabled}
            value={value}
            placeholder="Describe the ticket… Drop or paste images to embed WebP previews."
            data-testid="ticket-description"
            onChange={(e) => onChange(e.target.value)}
            onPaste={(e) => {
              const items = Array.from(e.clipboardData?.items ?? []);
              const pastedImages = items
                .filter((item) => item.type.startsWith("image/"))
                .map((item) => item.getAsFile())
                .filter((f): f is File => f !== null);
              if (pastedImages.length > 0) {
                e.preventDefault();
                void handleFiles(pastedImages);
              }
            }}
          />
        </div>
      ) : (
        <div className="min-h-24 w-full rounded-(--radius-component) border border-gray-200 bg-gray-50/60 p-3 dark:border-gray-700 dark:bg-gray-900/60">
          {value.trim() ? (
            <TicketDescriptionView value={value} />
          ) : (
            <Paragraph variant="muted" size="sm">
              Nothing to preview yet.
            </Paragraph>
          )}
        </div>
      )}

      {uploadError && (
        <Paragraph
          role="alert"
          size="sm"
          className="text-red-700 dark:text-red-400"
          data-testid="ticket-image-upload-error"
        >
          {uploadError}
        </Paragraph>
      )}
    </div>
  );
}
