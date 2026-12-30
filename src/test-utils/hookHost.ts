import type { i18n as I18n } from "i18next";
import React, { isValidElement, type ReactElement, type ReactNode } from "react";
import { I18nContext } from "react-i18next";

/**
 * Runs one component's own render function with state that survives re-renders,
 * so tests can call its handlers without a DOM. Children are not rendered and
 * effects do not run: each `render()` returns the component's element tree.
 */
export function hookHost<P>(component: (props: P) => ReactNode, props: P, i18n: I18n) {
  const dispatcherRef = (React as any).__SECRET_INTERNALS_DO_NOT_USE_OR_YOU_WILL_BE_FIRED
    .ReactCurrentDispatcher;
  const slots: any[] = [];
  let cursor = 0;
  const slot = <T>(create: () => T): T => {
    const index = cursor++;
    if (!(index in slots)) slots[index] = create();
    return slots[index];
  };
  const resolve = (value: any, previous?: unknown) =>
    typeof value === "function" ? value(previous) : value;

  const dispatcher = {
    useState: (initial: unknown) => {
      const state = slot(() => {
        const cell = {
          value: resolve(initial),
          set: (next: unknown) => { cell.value = resolve(next, cell.value); },
        };
        return cell;
      });
      return [state.value, state.set];
    },
    useRef: (initial: unknown) => slot(() => ({ current: initial })),
    useMemo: (create: () => unknown) => create(),
    useCallback: (callback: unknown) => callback,
    useContext: (context: any) => context === I18nContext ? { i18n } : context._currentValue,
    useSyncExternalStore: (_subscribe: unknown, getSnapshot: () => unknown) => getSnapshot(),
    useEffect: () => {},
    useLayoutEffect: () => {},
    useDebugValue: () => {},
  };

  return {
    render(): ReactNode {
      cursor = 0;
      const previous = dispatcherRef.current;
      dispatcherRef.current = dispatcher;
      try {
        return component(props);
      } finally {
        dispatcherRef.current = previous;
      }
    },
  };
}

/** All elements in a tree, including those passed through props other than `children`. */
export function elements(node: unknown): ReactElement<any>[] {
  if (Array.isArray(node)) return node.flatMap(elements);
  if (!isValidElement<any>(node)) return [];
  return [node, ...Object.values(node.props ?? {}).flatMap(elements)];
}

/** The text written directly inside an element and its descendants. */
export function textOf(node: unknown): string {
  if (typeof node === "string" || typeof node === "number") return String(node);
  if (Array.isArray(node)) return node.map(textOf).join("");
  return isValidElement<any>(node) ? textOf(node.props.children) : "";
}
