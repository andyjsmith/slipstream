import { defineConfig } from 'astro/config';
import starlight from '@astrojs/starlight';
import linksValidator from 'starlight-links-validator';

const repo = 'https://github.com/andyjsmith/slipstream';

export default defineConfig({
  site: 'https://andyjsmith.github.io',
  base: '/slipstream',
  trailingSlash: 'always',
  integrations: [
    starlight({
      title: 'Slipstream',
      description: 'Remote desktop for Linux and Windows machines without a GPU',
      logo: { light: '../brand/logo.svg', dark: '../brand/logo-on-dark.svg', alt: 'Slipstream', replacesTitle: true },
      favicon: '/favicon.svg',
      social: [{ icon: 'github', label: 'GitHub', href: repo }],
      editLink: { baseUrl: `${repo}/edit/main/docs/` },
      lastUpdated: true,
      customCss: ['@fontsource/sora/latin-600.css', './src/styles/custom.css'],
      components: { Hero: './src/components/Hero.astro' },
      plugins: [linksValidator()],
      sidebar: [
        { label: 'Getting started', items: ['start/overview', 'start/quick-start'] },
        {
          label: 'Viewer',
          items: ['viewer/connecting', 'viewer/mobile', 'viewer/settings', 'viewer/keys-and-mouse', 'viewer/devices', 'viewer/command-line', 'viewer/troubleshooting'],
        },
        {
          label: 'Host',
          items: [
            'host/compatibility', 'host/linux', 'host/linux-desktops', 'host/local-desktop', 'host/windows', 'host/macos', 'host/proxmox',
            'host/performance', 'host/security', 'host/options', 'host/troubleshooting',
          ],
        },
        {
          label: 'Technical reference',
          items: [
            'technical/architecture', 'technical/protocol', 'technical/video', 'technical/linux', 'technical/software-rendering',
            'technical/windows', 'technical/library', 'technical/web', 'technical/building',
          ],
        },
        { label: 'Project', items: ['project/roadmap', 'project/license'] },
      ],
    }),
  ],
});
