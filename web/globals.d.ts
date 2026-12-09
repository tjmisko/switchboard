// The page passes these values as JavaScript coerces them; the overloads say so.

interface DateConstructor {
  parse(s: string | null | undefined): number;
}

interface Element {
  setAttribute(qualifiedName: string, value: string | number | boolean): void;
}

declare function isFinite(number: number | string | null | undefined): boolean;

interface NumberConstructor {
  isFinite(number: unknown): number is number;
  isInteger(number: unknown): number is number;
}
