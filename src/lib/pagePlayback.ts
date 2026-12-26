// Detached players register for their lifetime so pause and replay need no listeners.
export const detachedAudio = new Set<HTMLAudioElement>();

export const hasActivePlayback = (): boolean =>
  [...detachedAudio, ...document.querySelectorAll<HTMLMediaElement>("audio, video")]
    .some((media) => !media.paused && !media.ended && !media.error);
