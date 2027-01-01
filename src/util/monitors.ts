import type { CastMonitor } from '../stores/cast';

/** Names monitors by where they are, if they're simply next to each other. */
export function monitorPositions(monitors: CastMonitor[]) {
    const sorted = [...monitors].sort((a, b) => a.left - b.left);
    const names =
        { 2: ['Left', 'Right'], 3: ['Left', 'Middle', 'Right'] }[
            sorted.length
        ] ?? [];
    const sideBySide = sorted.every(
        (m, i) => i === 0 || sorted[i - 1].left + sorted[i - 1].width <= m.left
    );

    return new Map(
        sorted.map((m, i) => [m.name, sideBySide ? (names[i] ?? '') : ''])
    );
}
