<script lang="ts">
    const isLinux = /Linux/.test(navigator.userAgent);
</script>

<details class="mt-2">
    <summary class="cursor-pointer underline">A device isn't here?</summary>
    <p class="mt-1">
        Both devices need the newest Isaac Utils, on the same network. If one
        finds the other but not the other way around, a firewall is in the way.
    </p>
    {#if isLinux}
        <p class="mt-1">Fedora allows this by default. Elsewhere, try:</p>
        <code class="block mt-1 break-words select-all">
            sudo firewall-cmd --add-port=27800/tcp --add-port=5353/udp
            --permanent &amp;&amp; sudo firewall-cmd --reload
        </code>
        <p class="mt-1">or, on Ubuntu:</p>
        <code class="block mt-1 break-words select-all">
            sudo ufw allow 27800/tcp &amp;&amp; sudo ufw allow 5353/udp
        </code>
    {:else}
        <p class="mt-1">
            In Windows, search for “Allow an app through Windows Firewall” and
            tick Isaac Utils for your kind of network.
        </p>
    {/if}
</details>
