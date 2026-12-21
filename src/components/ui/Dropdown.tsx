import React, {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { createPortal } from "react-dom";
import { isComposingKeyEvent } from "@/lib/utils/keyboard";
import { useTranslation } from "react-i18next";
import { usePresence } from "@/hooks/usePresence";

export interface DropdownOption {
  value: string;
  label: string;
  /** Undecorated name for sorting when the display label includes a status. */
  sortLabel?: string;
  disabled?: boolean;
  className?: string;
  title?: string;
}

export interface DropdownProps {
  id?: string;
  options: DropdownOption[];
  className?: string;
  selectedValue: string | null;
  onSelect: (value: string) => void;
  placeholder?: string;
  disabled?: boolean;
  onRefresh?: () => void;
  ariaLabel?: string;
  /** Open the menu upward instead of downward */
  dropUp?: boolean;
}

export const Dropdown: React.FC<DropdownProps> = ({
  id,
  options,
  selectedValue,
  onSelect,
  className = "",
  placeholder,
  disabled = false,
  onRefresh,
  ariaLabel,
  dropUp = true,
}) => {
  const { t } = useTranslation();
  const triggerId = React.useId();
  const listboxId = React.useId();
  const optionValuesKey = JSON.stringify(options.map((option) => option.value));
  const [isOpen, setIsOpen] = useState(false);
  const [highlightedIndex, setHighlightedIndex] = useState(-1);
  const dropdownRef = useRef<HTMLDivElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const searchBufferRef = useRef("");
  const searchTimeoutRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const [menuStyle, setMenuStyle] = useState<React.CSSProperties | null>(null);

  const updateMenuPosition = useCallback(() => {
    if (!isOpen || !dropdownRef.current) {
      return;
    }

    const rect = dropdownRef.current.getBoundingClientRect();
    const edgeGap = 8;
    const anchorGap = 4;
    const menuWidth = Math.min(rect.width, window.innerWidth - edgeGap * 2);
    const left = Math.min(
      Math.max(edgeGap, rect.left),
      window.innerWidth - menuWidth - edgeGap,
    );
    const availableAbove = rect.top - anchorGap - edgeGap;
    const availableBelow =
      window.innerHeight - rect.bottom - anchorGap - edgeGap;
    const openUp = dropUp
      ? availableAbove >= 120 || availableAbove >= availableBelow
      : !(availableBelow >= 120 || availableBelow >= availableAbove);
    const availableHeight = openUp ? availableAbove : availableBelow;

    setMenuStyle({
      left,
      width: menuWidth,
      maxHeight: Math.max(0, Math.min(240, availableHeight)),
      ...(openUp
        ? { bottom: window.innerHeight - rect.top + anchorGap }
        : { top: rect.bottom + anchorGap }),
    });
  }, [dropUp, isOpen]);

  useEffect(() => {
    const handleClickOutside = (event: MouseEvent) => {
      const target = event.target as Node;
      if (
        dropdownRef.current &&
        !dropdownRef.current.contains(target) &&
        !listRef.current?.contains(target)
      ) {
        setIsOpen(false);
      }
    };
    document.addEventListener("mousedown", handleClickOutside);
    return () => document.removeEventListener("mousedown", handleClickOutside);
  }, []);

  const menuPresence = usePresence(isOpen && !disabled);

  useLayoutEffect(() => {
    // Keep the last position while closed so the exit animation stays anchored.
    if (!isOpen) {
      return;
    }

    updateMenuPosition();
    window.addEventListener("resize", updateMenuPosition);
    window.addEventListener("scroll", updateMenuPosition, true);
    return () => {
      window.removeEventListener("resize", updateMenuPosition);
      window.removeEventListener("scroll", updateMenuPosition, true);
    };
  }, [isOpen, updateMenuPosition]);

  // Reset for opening, selection, or option order changes, not fresh array references.
  useEffect(() => {
    if (isOpen) {
      const optionValues = JSON.parse(optionValuesKey) as string[];
      const selectedIndex = selectedValue === null ? -1 : optionValues.indexOf(selectedValue);
      setHighlightedIndex(selectedIndex >= 0 ? selectedIndex : 0);
    }
  }, [isOpen, optionValuesKey, selectedValue]);

  // Scroll highlighted item into view
  useEffect(() => {
    if (isOpen && highlightedIndex >= 0 && listRef.current) {
      const items = listRef.current.querySelectorAll('button');
      if (items[highlightedIndex]) {
        items[highlightedIndex].scrollIntoView({ block: 'nearest' });
      }
    }
  }, [highlightedIndex, isOpen]);

  const selectedOption = options.find(
    (option) => option.value === selectedValue,
  );

  const handleSelect = (value: string) => {
    onSelect(value);
    setIsOpen(false);
  };

  const handleToggle = () => {
    if (disabled) return;
    if (!isOpen && onRefresh) onRefresh();
    setIsOpen(!isOpen);
  };

  // Keyboard navigation handler
  const handleKeyDown = useCallback((e: React.KeyboardEvent) => {
    if (disabled || isComposingKeyEvent(e.nativeEvent)) return;
    if (!isOpen) {
      if (e.key === 'Enter' || e.key === ' ' || e.key === 'ArrowDown') {
        e.preventDefault();
        setIsOpen(true);
      }
      return;
    }

    switch (e.key) {
      case 'ArrowDown':
        e.preventDefault();
        setHighlightedIndex(prev =>
          prev < options.length - 1 ? prev + 1 : prev
        );
        break;
      case 'ArrowUp':
        e.preventDefault();
        setHighlightedIndex(prev => prev > 0 ? prev - 1 : prev);
        break;
      case 'Enter':
      case ' ':
        e.preventDefault();
        if (highlightedIndex >= 0 && highlightedIndex < options.length) {
          const option = options[highlightedIndex];
          if (!option.disabled) {
            handleSelect(option.value);
          }
        }
        break;
      case 'Escape':
        e.preventDefault();
        e.stopPropagation();
        setIsOpen(false);
        document.getElementById(id ?? triggerId)?.focus();
        break;
      case 'Home':
        e.preventDefault();
        setHighlightedIndex(0);
        break;
      case 'End':
        e.preventDefault();
        setHighlightedIndex(options.length - 1);
        break;
      default:
        // Type-ahead search: jump to first option starting with typed letter(s)
        if (e.key.length === 1 && !e.ctrlKey && !e.altKey && !e.metaKey) {
          e.preventDefault();
          
          // Clear previous timeout
          if (searchTimeoutRef.current) {
            clearTimeout(searchTimeoutRef.current);
          }
          
          // Add to search buffer
          searchBufferRef.current += e.key.toLowerCase();
          
          // Find first matching option
          const searchStr = searchBufferRef.current;
          const matchIndex = options.findIndex(opt =>
            (opt.sortLabel ?? opt.label).toLowerCase().startsWith(searchStr)
          );
          
          if (matchIndex >= 0) {
            setHighlightedIndex(matchIndex);
          }
          
          // Clear buffer after 500ms of no typing
          searchTimeoutRef.current = setTimeout(() => {
            searchBufferRef.current = "";
          }, 500);
        }
        break;
    }
  }, [disabled, id, triggerId, isOpen, options, highlightedIndex, handleSelect]);

  return (
    <div
      className={`relative ${isOpen ? "z-[120]" : ""} ${className}`}
      ref={dropdownRef}
    >
      <button
        id={id ?? triggerId}
        type="button"
        role="combobox"
        aria-label={ariaLabel}
        aria-haspopup="listbox"
        aria-expanded={isOpen}
        aria-controls={listboxId}
        aria-activedescendant={
          isOpen && highlightedIndex >= 0
            ? `${listboxId}-option-${highlightedIndex}`
            : undefined
        }
        className={`px-3 py-2 text-sm font-medium bg-[#1e1e1e]/80 multi:bg-(--well) border border-(--line,#3c3c3c) rounded-md multi:rounded-lg min-w-[200px] w-full text-left grid grid-cols-[minmax(0,1fr)_auto] gap-2 items-center transition-all duration-200 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-(--accent,#ff4d8d)/60 ${
          disabled
            ? "opacity-40 cursor-not-allowed"
            : "hover:bg-[#252525]/80 multi:hover:bg-(--well) hover:border-(--line-strong,#4a4a4a) cursor-pointer"
        } ${selectedOption?.className || "text-(--ink,#e8e8e8)"}`}
        onClick={handleToggle}
        onKeyDown={handleKeyDown}
        disabled={disabled}
      >
        <span className="min-w-0 truncate">
          {selectedOption?.label || (placeholder ?? t("interfaceDefaults.choose"))}
        </span>
        <svg
          aria-hidden="true"
          className={`w-4 h-4 transition-transform duration-200 text-(--ink-4,#6b6b6b) ${isOpen ? "transform rotate-180" : ""}`}
          fill="none"
          stroke="currentColor"
          viewBox="0 0 24 24"
        >
          <path
            strokeLinecap="round"
            strokeLinejoin="round"
            strokeWidth={2}
            d="M19 9l-7 7-7-7"
          />
        </svg>
      </button>
      {menuPresence.isMounted &&
        createPortal(
          <div
            id={listboxId}
            ref={listRef}
            role="listbox"
            aria-labelledby={id ?? triggerId}
            data-state={menuPresence.state}
            data-placement={menuStyle?.bottom !== undefined ? "top" : "bottom"}
            className="app-popover fixed z-[9998] overflow-y-auto rounded-lg border border-(--line,#3c3c3c) bg-[#252525]/98 multi:bg-(--raised) p-1 shadow-[0_12px_40px_rgba(0,0,0,0.5)] backdrop-blur-xl"
            style={
              menuStyle ?? {
                top: 0,
                left: 0,
                visibility: "hidden",
              }
            }
            onKeyDown={handleKeyDown}
          >
            {options.length === 0 ? (
              <div role="status" className="px-3 py-2 text-sm text-(--ink-4,#6b6b6b)">
                {t("common.noOptionsFound")}
              </div>
            ) : (
              options.map((option, index) => (
                <button
                  key={option.value}
                  id={`${listboxId}-option-${index}`}
                  type="button"
                  role="option"
                  aria-selected={selectedValue === option.value}
                  tabIndex={-1}
                  className={`w-full px-3 py-2 text-sm text-left rounded-md transition-all duration-150 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-(--accent,#ff4d8d)/60 ${
                    selectedValue === option.value
                      ? `bg-(--accent,#ff4d8d)/20 font-medium ${option.className || "text-(--accent,#ff4d8d)"}`
                      : index === highlightedIndex
                        ? `bg-[#ffffff]/10 multi:bg-white/10 ${option.className || "text-(--ink,#e8e8e8)"}`
                        : `hover:bg-[#ffffff]/5 multi:hover:bg-white/5 ${option.className || "text-(--ink,#e8e8e8)"}`
                  } ${option.disabled ? "opacity-40 cursor-not-allowed" : "cursor-pointer"}`}
                  onClick={() => handleSelect(option.value)}
                  disabled={option.disabled}
                  onMouseEnter={() => setHighlightedIndex(index)}
                  title={option.title}
                >
                  <span className="block whitespace-normal break-words">
                    {option.label}
                  </span>
                </button>
              ))
            )}
          </div>,
          document.body,
        )}
    </div>
  );
};
