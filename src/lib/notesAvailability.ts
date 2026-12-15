import { commands } from "@/bindings";

// Store builds and packaged installs never offer experimental Notes.
let available = false;
export const notesAvailability: Promise<boolean> = commands
  .isNotesAvailable()
  .then((value) => (available = value))
  .catch(() => (available = false));

export const isNotesAvailable = (): boolean => available;
