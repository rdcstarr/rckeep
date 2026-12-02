import type { RefObject } from "react";
import { Search, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { SymbolIcon } from "@/components/NativeIcons";
import { Button } from "@/components/ui/button";

interface Props {
  value: string;
  onChange: (value: string) => void;
  inputRef: RefObject<HTMLInputElement | null>;
}

/** The toolbar's search field: a 36pt Liquid Glass capsule with a magnifier, a "Search" placeholder and a clear button once something is typed. */
export default function SearchField({ value, onChange, inputRef }: Props) {
  const { t } = useTranslation();

  return (
    <div className="liquid-glass flex h-9 w-[220px] shrink-0 items-center gap-1.5 rounded-full pr-1.5 pl-3 focus-within:ring-[3px] focus-within:ring-ring">
      <span className="text-muted-foreground">
        <SymbolIcon name="magnifyingglass" size={14} fallback={<Search className="size-3.5" />} />
      </span>
      <input
        ref={inputRef}
        type="search"
        role="searchbox"
        value={value}
        onChange={(event) => onChange(event.target.value)}
        onKeyDown={(event) => {
          if (event.key === "Escape" && value !== "") {
            event.preventDefault();
            event.stopPropagation();
            onChange("");
          }
        }}
        placeholder={t("search.placeholder")}
        aria-label={t("search.placeholder")}
        autoComplete="off"
        autoCapitalize="off"
        spellCheck={false}
        className="min-w-0 flex-1 bg-transparent text-sm outline-none placeholder:text-muted-foreground [&::-webkit-search-cancel-button]:hidden"
      />
      {value !== "" && (
        <Button
          type="button"
          variant="toolbar"
          size="icon-xs"
          aria-label={t("search.clear")}
          onClick={() => {
            onChange("");
            inputRef.current?.focus();
          }}
          className="rounded-full text-muted-foreground"
        >
          <SymbolIcon name="xmark.circle.fill" size={14} fallback={<X />} />
        </Button>
      )}
    </div>
  );
}
