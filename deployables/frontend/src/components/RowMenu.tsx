import type { ComponentProps, ReactElement, ReactNode } from "react";
import { ContextMenu } from "radix-ui";
import { cn } from "@/lib/utils";

/** Right click menu of a row in a list */
export function RowMenu({
  items,
  children,
}: {
  items: ReactNode;
  children: ReactElement;
}) {
  return (
    <ContextMenu.Root>
      <ContextMenu.Trigger asChild>{children}</ContextMenu.Trigger>
      <ContextMenu.Portal>
        <ContextMenu.Content className="z-50 min-w-40 border border-border bg-popover py-1 text-sm text-popover-foreground">
          {items}
        </ContextMenu.Content>
      </ContextMenu.Portal>
    </ContextMenu.Root>
  );
}

export const RowMenuItem = ({
  className,
  ...props
}: ComponentProps<typeof ContextMenu.Item>) => (
  <ContextMenu.Item
    className={cn(
      "cursor-pointer px-3 py-1 outline-none select-none data-highlighted:bg-accent",
      className,
    )}
    {...props}
  />
);

export const RowMenuLabel = (
  props: ComponentProps<typeof ContextMenu.Label>,
) => (
  <ContextMenu.Label
    className="px-3 py-1 text-xs text-muted-foreground select-none"
    {...props}
  />
);
