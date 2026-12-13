// @ts-check

const {themes} = require('prism-react-renderer');

/** @type {import('@docusaurus/types').Config} */
const config = {
  title: 'Shine',
  tagline: 'Manage everyday script tools, application configuration, and on-demand encrypted secrets',
  url: 'https://biulight.github.io',
  baseUrl: '/shine/',
  organizationName: 'biulight',
  projectName: 'shine',
  trailingSlash: false,
  onBrokenLinks: 'throw',
  markdown: {
    hooks: {
      onBrokenMarkdownLinks: 'throw',
    },
  },
  headTags: [
    {
      tagName: 'meta',
      attributes: {
        name: 'algolia-site-verification',
        content: '9AB35D512F56BC26',
      },
    },
  ],
  i18n: {
    defaultLocale: 'en',
    locales: ['en', 'zh-Hans'],
    localeConfigs: {
      en: {
        label: 'English',
        htmlLang: 'en',
      },
      'zh-Hans': {
        label: '简体中文',
        htmlLang: 'zh-CN',
      },
    },
  },
  presets: [
    [
      'classic',
      /** @type {import('@docusaurus/preset-classic').Options} */ ({
        docs: {
          path: '../docs/manual',
          routeBasePath: '/',
          sidebarPath: require.resolve('./sidebars.js'),
          lastVersion: '2.14',
          versions: {
            current: {
              label: 'Next',
              path: 'next',
              banner: 'unreleased',
            },
            '2.14': {
              label: '2.14',
              path: '',
              banner: 'none',
            },
            '1.8': {
              label: '1.8.x',
              path: '1.8',
              banner: 'none',
            },
          },
          editUrl: ({version, locale, docPath}) => {
            // Frozen releases are snapshots from their tags, not editable
            // sources on the release branch.
            if (version !== 'current') {
              return undefined;
            }
            const contentRoot =
              locale === 'en'
                ? 'docs/manual'
                : 'website/i18n/zh-Hans/docusaurus-plugin-content-docs/current';
            return `https://github.com/biulight/shine/edit/release/${contentRoot}/${docPath}`;
          },
          showLastUpdateAuthor: true,
          showLastUpdateTime: true,
        },
        blog: false,
        theme: {
          customCss: require.resolve('./src/css/custom.css'),
        },
      }),
    ],
  ],
  themeConfig:
    /** @type {import('@docusaurus/preset-classic').ThemeConfig} */ ({
      navbar: {
        title: 'Shine',
        items: [
          {
            type: 'docSidebar',
            sidebarId: 'manual',
            label: 'Documentation',
            position: 'left',
          },
          {
            type: 'localeDropdown',
            position: 'right',
          },
          {
            type: 'docsVersionDropdown',
            position: 'right',
          },
          {
            href: 'https://github.com/biulight/shine',
            label: 'GitHub',
            position: 'right',
          },
        ],
      },
      footer: {
        style: 'dark',
        links: [
          {
            title: 'Documentation',
            items: [
              {label: 'Installation', to: '/installation'},
              {label: 'Quick start', to: '/quick-start'},
              {label: 'Command reference', to: '/reference/commands'},
            ],
          },
          {
            title: 'Project',
            items: [
              {label: 'GitHub', href: 'https://github.com/biulight/shine'},
              {label: 'Releases', href: 'https://github.com/biulight/shine/releases'},
              {label: 'Report an issue', href: 'https://github.com/biulight/shine/issues'},
            ],
          },
          {
            title: 'Biulight',
            items: [
              {label: 'Knowledge base', href: 'https://blog.biulight.top/timeline/knowledge'},
            ],
          },
        ],
        copyright: `Copyright © ${new Date().getFullYear()} Biulight. Built with Docusaurus.`,
      },
      prism: {
        theme: {
          ...themes.github,
          styles: [...themes.github.styles, {types: ['shine-command'], style: {color: '#16713b'}}],
        },
        darkTheme: {
          ...themes.dracula,
          styles: [...themes.dracula.styles, {types: ['shine-command'], style: {color: '#50fa7b'}}],
        },
        additionalLanguages: ['powershell', 'toml', 'bash', 'ini', 'ignore'],
      },
      algolia: {
        appId: 'YHLGHU6YJW',
        apiKey: 'f98ead6d66fcf033336e3bafed29ea76',
        indexName: 'shine',
        contextualSearch: true,
        searchPagePath: 'search',
      },
    }),
};

module.exports = config;
