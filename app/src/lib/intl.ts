const formatters = new Map<string, unknown>();

/** Returns the formatter already built for this kind, language and options, building it the first time they are asked for. */
function cached<T>(kind: string, language: string, options: object, build: () => T): T {
  const key = `${kind}|${language}|${JSON.stringify(options)}`;
  if (!formatters.has(key)) formatters.set(key, build());
  return formatters.get(key) as T;
}

// There is no date formatter here: one keeps the time zone it was built in, and the Mac may be taken to another.

/** A number formatter for the language, shared with every caller that asks for the same options. */
export function numberFormat(language: string, options: Intl.NumberFormatOptions): Intl.NumberFormat {
  return cached("number", language, options, () => new Intl.NumberFormat(language, options));
}

/** A text collator for the language, shared with every caller that asks for the same options. */
export function collator(language: string, options: Intl.CollatorOptions): Intl.Collator {
  return cached("collator", language, options, () => new Intl.Collator(language, options));
}
