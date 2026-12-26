const normalizeSearchFragment = (value: string): string =>
  value
    .toLocaleLowerCase()
    .normalize("NFKD")
    .replace(/[\u0300-\u036f]/g, "")
    .replace(/[\s_\\/\-\u2013\u2014]+/g, " ");

export const normalizeSearchText = (value: string): string =>
  normalizeSearchFragment(value).trim().replace(/\s+/g, " ");

const splitSearchWords = (normalizedText: string): string[] =>
  normalizedText.split(/[^\p{L}\p{N}]+/u).filter(Boolean);

/**
 * True when a query of several words has every word somewhere in `normalizedTexts`, in any order.
 * Words match from their beginning; one-letter words must match a whole word, so they add no noise.
 */
export const matchesEverySearchWord = (
  normalizedTexts: readonly string[],
  normalizedQuery: string,
): boolean => {
  const queryWords = splitSearchWords(normalizedQuery);
  if (queryWords.length < 2) return false;

  const textWords = normalizedTexts.flatMap(splitSearchWords);
  return queryWords.every((queryWord) =>
    textWords.some((textWord) =>
      queryWord.length === 1
        ? textWord === queryWord
        : textWord.startsWith(queryWord),
    ),
  );
};

/** Score of a match on separate words: always below every match on the whole query (0-3). */
export const WORD_MATCH_SCORE = 4;

/** Lower is better; `Infinity` means no match. All arguments must be normalized. */
export const getSettingsSearchScore = (
  labels: readonly string[],
  groups: readonly string[],
  keywords: readonly string[],
  normalizedQuery: string,
): number => {
  const includesQuery = (text: string) => text.includes(normalizedQuery);
  if (labels.some((label) => label.startsWith(normalizedQuery))) return 0;
  if (labels.some(includesQuery)) return 1;
  if (groups.some(includesQuery)) return 2;
  if (keywords.some(includesQuery)) return 3;
  return matchesEverySearchWord(
    [...labels, ...groups, ...keywords],
    normalizedQuery,
  )
    ? WORD_MATCH_SCORE
    : Number.POSITIVE_INFINITY;
};

export const findNormalizedMatchRange = (
  text: string,
  query: string,
): [number, number] | null => {
  const normalizedQuery = normalizeSearchText(query);
  if (!normalizedQuery) return null;

  const sourceRanges: Array<[number, number]> = [];
  let normalizedText = "";
  let sourceOffset = 0;

  for (const character of text) {
    const characterEnd = sourceOffset + character.length;
    const normalizedCharacter = normalizeSearchFragment(character);

    for (const normalizedPart of normalizedCharacter) {
      if (normalizedPart === " ") {
        if (normalizedText.length === 0 || normalizedText.endsWith(" ")) {
          continue;
        }
      }

      normalizedText += normalizedPart;
      sourceRanges.push([sourceOffset, characterEnd]);
    }
    sourceOffset = characterEnd;
  }

  if (normalizedText.endsWith(" ")) {
    normalizedText = normalizedText.slice(0, -1);
    sourceRanges.pop();
  }

  const normalizedStart = normalizedText.indexOf(normalizedQuery);
  if (normalizedStart < 0) return null;

  const firstRange = sourceRanges[normalizedStart];
  const lastRange = sourceRanges[normalizedStart + normalizedQuery.length - 1];
  return firstRange && lastRange ? [firstRange[0], lastRange[1]] : null;
};
