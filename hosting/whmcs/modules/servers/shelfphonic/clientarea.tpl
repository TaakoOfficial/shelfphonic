{if $problem}
    <p>{$problem|escape}</p>
{else}
    <p><a href="{$url|escape}" target="_blank" rel="noopener">{$url|escape}</a></p>
    {if $setupToken}
        <p>Open the address above and create the administrator account with this setup code:</p>
        <p><code>{$setupToken|escape}</code></p>
    {/if}
{/if}
