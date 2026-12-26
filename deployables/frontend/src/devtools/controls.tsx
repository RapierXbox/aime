// The shadcn buttons are rounded and spaced for forms. These fill a toolbar cell edge to edge.
import { ChevronsUpDown } from "lucide-react";
import { cn } from "@/lib/utils";

const cell =
  "h-7 bg-background px-2 text-xs outline-none hover:bg-muted focus-visible:bg-muted disabled:text-muted-foreground disabled:opacity-60 disabled:hover:bg-background";

export function Button({
  className,
  ...props
}: React.ComponentProps<"button">) {
  return (
    <button
      type="button"
      className={cn(
        cell,
        "inline-flex items-center justify-center gap-1.5 whitespace-nowrap [&_svg]:size-3.5",
        className,
      )}
      {...props}
    />
  );
}

export function Select({
  className,
  ...props
}: React.ComponentProps<"select">) {
  // the native control has rounded corners
  return (
    <span className={cn("relative h-7 min-w-0", className)}>
      <select
        className={cn(cell, "size-full appearance-none pr-6")}
        {...props}
      />
      <ChevronsUpDown className="pointer-events-none absolute top-1/2 right-1.5 size-3 -translate-y-1/2 text-muted-foreground" />
    </span>
  );
}

export function SectionTitle({ children }: { children: React.ReactNode }) {
  return (
    <h2 className="flex h-7 shrink-0 items-center border-b border-border bg-muted px-3 text-xs font-medium">
      {children}
    </h2>
  );
}
