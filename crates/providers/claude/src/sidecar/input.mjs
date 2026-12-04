import { open } from "node:fs/promises";

const IMAGE_BYTES = 5 * 1024 * 1024;
const ALL_IMAGES_BYTES = 16 * 1024 * 1024;

export async function promptContent(text, files, signal) {
  const content = [];
  const references = [];
  let remaining = ALL_IMAGES_BYTES;
  for (const file of files) {
    signal.throwIfAborted();
    if (!file.image) {
      references.push(JSON.stringify(file.path));
      continue;
    }
    const bytes = await readImage(file.path, Math.min(remaining, IMAGE_BYTES), signal);
    remaining -= bytes.length;
    const mediaType = imageMediaType(bytes);
    if (!mediaType) {
      throw new Error(`Unsupported or invalid Claude image: ${file.path}. Use PNG, JPEG, GIF, or WebP.`);
    }
    content.push({ type: "image", source: { type: "base64", media_type: mediaType, data: bytes.toString("base64") } });
  }
  if (references.length) text += `\n\nAttached files:\n${references.join("\n")}`;
  if (text.trim()) content.push({ type: "text", text });
  if (!content.length) throw new Error("Claude needs a message or an attachment");
  return content;
}

async function readImage(path, limit, signal) {
  const file = await open(path, "r");
  try {
    const info = await file.stat();
    const { size } = info;
    if (!info.isFile() || size > limit) {
      throw new Error(`Claude image exceeds the attachment limits of 5 MiB each and 16 MiB total: ${path}`);
    }
    // Use the measured size plus one byte, so a concurrently appended file cannot exceed the cap.
    const bytes = Buffer.alloc(size + 1);
    let offset = 0;
    while (offset < bytes.length) {
      signal.throwIfAborted();
      const { bytesRead } = await file.read(bytes, offset, bytes.length - offset, offset);
      if (bytesRead === 0) break;
      offset += bytesRead;
    }
    if (offset !== size) throw new Error(`Claude image changed while it was being read: ${path}`);
    return bytes.subarray(0, size);
  } finally {
    await file.close();
  }
}

function imageMediaType(bytes) {
  if (bytes.length >= 24 && bytes.subarray(0, 8).equals(Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]))
      && bytes.toString("ascii", 12, 16) === "IHDR") return "image/png";
  if (bytes.length >= 4 && bytes[0] === 255 && bytes[1] === 216 && bytes[2] === 255
      && bytes.at(-2) === 255 && bytes.at(-1) === 217) return "image/jpeg";
  if (bytes.length >= 14 && ["GIF87a", "GIF89a"].includes(bytes.toString("ascii", 0, 6))) return "image/gif";
  if (bytes.length >= 16 && bytes.toString("ascii", 0, 4) === "RIFF"
      && bytes.toString("ascii", 8, 12) === "WEBP") return "image/webp";
}

export function questionsFor(input) {
  if (!Array.isArray(input.questions) || !input.questions.length) return [];
  if (input.questions.some((item) => typeof item?.question !== "string" || !item.question.trim())) return [];
  return input.questions.map((item, index) => ({
    id: String(index), question: item.question, header: item.header,
    options: item.options, multiSelect: item.multiSelect === true, allowCustomAnswer: true,
  }));
}

export function questionAnswers(questions, answers) {
  const entries = [];
  for (const item of questions) {
    const values = answers?.[item.id]?.answers;
    if (!Array.isArray(values) || !values.length || (!item.multiSelect && values.length !== 1)
        || values.some((value) => typeof value !== "string" || !value.trim())) return null;
    entries.push([item.question, values.join(", ")]);
  }
  return Object.fromEntries(entries);
}
