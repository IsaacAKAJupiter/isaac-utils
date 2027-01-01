<script lang="ts" generics="T">
    let {
        label,
        options,
        value,
        onPick,
    }: {
        label: string;
        options: { value: T; text: string }[];
        value: T;
        onPick: (value: T) => void;
    } = $props();
</script>

<div class="flex flex-wrap gap-2" role="group" aria-label={label}>
    {#each options as option}
        <button
            class="border rounded px-3 py-1 {option.value === value
                ? 'bg-white text-black border-white'
                : 'border-white border-opacity-50 hover:border-opacity-100'}"
            aria-pressed={option.value === value}
            onclick={() => onPick(option.value)}
        >
            {option.text}
        </button>
    {/each}
</div>
