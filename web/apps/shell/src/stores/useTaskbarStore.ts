import { useShellStore } from "./useShellStore";

/**
 * Left vertical taskbar state (docs/design.md "左侧垂直任务栏"):
 * pinned apps, their order, and the persisted dock position.
 */
export function useTaskbarStore(): {
  pinned: string[];
  order: string[];
  position: "left" | "bottom";
  isPinned: (id: string) => boolean;
  togglePinned: (id: string) => void;
  setPinnedOrder: (ids: string[]) => void;
} {
  const pinned = useShellStore((state) => state.taskbar.pinned);
  const order = useShellStore((state) => state.taskbar.order);
  const position = useShellStore((state) => state.taskbar.position);
  const togglePinned = useShellStore((state) => state.togglePinned);
  const setPinnedOrder = useShellStore((state) => state.setPinnedOrder);
  return {
    pinned,
    order,
    position,
    isPinned: (id) => pinned.includes(id),
    togglePinned,
    setPinnedOrder,
  };
}
