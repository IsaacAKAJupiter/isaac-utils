<script lang="ts">
    import type { CastState } from '../../stores/cast';
    import { configStore } from '../../stores/config';
    import { getConfigCopy, writeConfig } from '../../util/config';
    import LearnMore from './learn-more.svelte';

    let { cast }: { cast: CastState } = $props();

    let shown = $derived(
        cast.encoder === 'processor' &&
            !!$configStore &&
            !$configStore.cast.hideProcessorNote
    );

    async function dismiss() {
        const newConfig = getConfigCopy($configStore!);
        newConfig.cast.hideProcessorNote = true;
        configStore.set(newConfig);
        await writeConfig(newConfig);
    }
</script>

{#if shown}
    <div
        class="bg-accent rounded-sm p-4 mb-4 flex flex-wrap gap-2 items-center justify-between"
    >
        <p>
            Casting is using your processor, not your graphics card.
            <LearnMore />
        </p>
        <button
            class="border border-white/50 hover:border-white rounded-sm px-3 py-1"
            onclick={dismiss}
        >
            Dismiss
        </button>
    </div>
{/if}
