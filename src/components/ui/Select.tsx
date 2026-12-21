import React from "react";
import SelectComponent from "react-select";
import CreatableSelect from "react-select/creatable";
import type {
  ActionMeta,
  GroupBase,
  OptionsOrGroups,
  Props as ReactSelectProps,
  SingleValue,
  StylesConfig,
} from "react-select";

export type SelectOption = {
  value: string;
  label: string;
  group?: string;
  isDisabled?: boolean;
};

type BaseProps = {
  inputId?: string;
  value: string | null;
  options: SelectOption[];
  placeholder?: string;
  disabled?: boolean;
  isLoading?: boolean;
  isClearable?: boolean;
  onChange: (value: string | null, action: ActionMeta<SelectOption>) => void;
  onBlur?: () => void;
  className?: string;
  formatCreateLabel?: (input: string) => string;
};

type CreatableProps = {
  isCreatable: true;
  onCreateOption: (value: string) => void;
};

type NonCreatableProps = {
  isCreatable?: false;
  onCreateOption?: never;
};

export type SelectProps = BaseProps & (CreatableProps | NonCreatableProps);

const darkBg = "var(--well, rgba(30, 30, 30, 0.9))";
const darkBgHover = "var(--well, rgba(37, 37, 37, 0.95))";
const darkBgFocus = "var(--well, rgba(43, 43, 43, 0.98))";
const borderColor = "var(--line, #3c3c3c)";
const borderHover = "var(--line-strong, #4a4a4a)";
const accentPrimary = "var(--accent, #ff4d8d)";
const textPrimary = "var(--ink, #e8e8e8)";
const textMuted = "var(--ink-4, #6b6b6b)";

const selectStyles: StylesConfig<
  SelectOption,
  false,
  GroupBase<SelectOption>
> = {
  control: (base, state) => ({
    ...base,
    minHeight: 40,
    borderRadius: "var(--control-radius, 6px)",
    borderColor: state.isFocused ? accentPrimary : borderColor,
    boxShadow: state.isFocused
      ? "0 0 0 2px color-mix(in srgb, var(--accent, #ff4d8d) 20%, transparent)"
      : "var(--control-shadow, 0 2px 8px rgba(0, 0, 0, 0.2))",
    backgroundColor: state.isFocused ? darkBgFocus : darkBg,
    fontSize: "0.875rem",
    color: textPrimary,
    transition: "all 200ms ease",
    ":hover": {
      borderColor: borderHover,
      backgroundColor: darkBgHover,
    },
  }),
  valueContainer: (base) => ({
    ...base,
    paddingInline: 12,
    paddingBlock: 6,
  }),
  input: (base) => ({
    ...base,
    color: textPrimary,
  }),
  singleValue: (base) => ({
    ...base,
    color: textPrimary,
    fontWeight: 500,
  }),
  dropdownIndicator: (base, state) => ({
    ...base,
    color: state.isFocused ? accentPrimary : textMuted,
    transition: "color 200ms ease",
    ":hover": {
      color: accentPrimary,
    },
  }),
  clearIndicator: (base) => ({
    ...base,
    color: textMuted,
    ":hover": {
      color: accentPrimary,
    },
  }),
  // Enter animation only: react-select unmounts the menu immediately on close.
  menu: (provided, state) => ({
    ...provided,
    "--app-popover-shift": state.placement === "top" ? "6px" : "-6px",
    transformOrigin: state.placement === "top" ? "bottom center" : "top center",
    animation:
      "app-popover-in var(--motion-popover-enter-duration) var(--motion-ease-out)",
    zIndex: 9999,
    backgroundColor: "var(--raised, rgba(37, 37, 37, 0.98))",
    backdropFilter: "blur(12px) saturate(150%)",
    color: textPrimary,
    border: `1px solid ${borderColor}`,
    borderRadius: 8,
    boxShadow: "0 12px 40px rgba(0, 0, 0, 0.5)",
    overflow: "hidden",
  }),
  menuPortal: (base) => ({ ...base, zIndex: 9999 }),
  menuList: (base) => ({
    ...base,
    padding: 4,
  }),
  option: (base, state) => ({
    ...base,
    borderRadius: 4,
    backgroundColor: state.isSelected
      ? "color-mix(in srgb, var(--accent, #ff4d8d) 20%, transparent)"
      : state.isFocused
        ? "rgba(255, 255, 255, 0.05)"
        : "transparent",
    color: state.isSelected ? accentPrimary : textPrimary,
    cursor: state.isDisabled ? "not-allowed" : "pointer",
    opacity: state.isDisabled ? 0.4 : 1,
    transition: "all 150ms ease",
  }),
  groupHeading: (base) => ({
    ...base,
    color: "var(--ink-3, #a7a7a7)",
    fontSize: "0.7rem",
    letterSpacing: "0.06em",
    marginBlock: 4,
  }),
  placeholder: (base) => ({
    ...base,
    color: textMuted,
  }),
};

export const Select: React.FC<SelectProps> = React.memo(
  ({
    inputId,
    value,
    options,
    placeholder,
    disabled,
    isLoading,
    isClearable = true,
    onChange,
    onBlur,
    className = "",
    isCreatable,
    formatCreateLabel,
    onCreateOption,
  }) => {
    const selectValue = React.useMemo(() => {
      if (value === null) return null;
      const existing = options.find((option) => option.value === value);
      if (existing) return existing;
      return { value, label: value, isDisabled: false };
    }, [value, options]);

    const handleChange = (
      option: SingleValue<SelectOption>,
      action: ActionMeta<SelectOption>,
    ) => {
      onChange(option?.value ?? null, action);
    };

    const groupedOptions = React.useMemo<
      OptionsOrGroups<SelectOption, GroupBase<SelectOption>>
    >(() => {
      if (!options.some((option) => option.group)) {
        return options;
      }
      const groups = new Map<string, SelectOption[]>();
      for (const option of options) {
        const group = option.group?.trim() || "Other";
        const existing = groups.get(group);
        if (existing) existing.push(option);
        else groups.set(group, [option]);
      }
      return Array.from(groups, ([label, grouped]) => ({
        label,
        options: grouped,
      }));
    }, [options]);

    const sharedProps: Partial<
      ReactSelectProps<SelectOption, false, GroupBase<SelectOption>>
    > = {
      className,
      inputId,
      classNamePrefix: "app-select",
      value: selectValue,
      options: groupedOptions,
      onChange: handleChange,
      placeholder,
      isDisabled: disabled,
      isLoading,
      onBlur,
      isClearable,
      styles: selectStyles,
      menuPortalTarget: typeof document !== "undefined" ? document.body : null,
    };

    if (isCreatable) {
      return (
        <CreatableSelect<SelectOption, false, GroupBase<SelectOption>>
          {...sharedProps}
          onCreateOption={onCreateOption}
          formatCreateLabel={formatCreateLabel}
        />
      );
    }

    return (
      <SelectComponent<SelectOption, false, GroupBase<SelectOption>>
        {...sharedProps}
      />
    );
  },
);

Select.displayName = "Select";
