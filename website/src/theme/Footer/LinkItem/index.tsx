import React from 'react';
import FooterLinkItem from '@theme-original/Footer/LinkItem';
import type FooterLinkItemType from '@theme/Footer/LinkItem';
import type {WrapperProps} from '@docusaurus/types';
import {useLocation} from '@docusaurus/router';
import useDocusaurusContext from '@docusaurus/useDocusaurusContext';
import {usePluginData} from '@docusaurus/useGlobalData';

type Props = WrapperProps<typeof FooterLinkItemType>;

type DocsPluginData = {
  versions?: Array<{
    name: string;
    path: string;
    isLast?: boolean;
    docs?: Array<{path: string}>;
  }>;
};

function normalizePath(path: string): string {
  return path.length > 1 && path.endsWith('/') ? path.slice(0, -1) : path;
}

function stripBaseUrl(path: string, baseUrl: string): string {
  if (baseUrl !== '/' && path.startsWith(baseUrl)) {
    return path.slice(baseUrl.length - 1);
  }
  return path;
}

export default function FooterLinkItemWrapper(props: Props): React.JSX.Element {
  const {item} = props;
  const {pathname} = useLocation();
  const {siteConfig} = useDocusaurusContext();
  const docsData = usePluginData('docusaurus-plugin-content-docs') as
    | DocsPluginData
    | undefined;

  if (item.to && !item.href && item.to.startsWith('/') && docsData?.versions) {
    const normalizedPathname = normalizePath(pathname);
    const activeVersion = docsData.versions
      .filter((version) => !version.isLast && version.path)
      .sort((a, b) => b.path.length - a.path.length)
      .find((version) => {
        const versionPath = normalizePath(version.path);
        return (
          normalizedPathname === versionPath ||
          normalizedPathname.startsWith(`${versionPath}/`)
        );
      });

    if (activeVersion) {
      const versionPath = normalizePath(activeVersion.path);
      const targetFullPath =
        item.to === '/'
          ? versionPath
          : normalizePath(`${versionPath}${item.to}`);
      const hasTargetDoc = activeVersion.docs?.some(
        (doc) => normalizePath(doc.path) === targetFullPath,
      );
      if (hasTargetDoc) {
        const rewrittenTo = stripBaseUrl(targetFullPath, siteConfig.baseUrl);
        return (
          <FooterLinkItem {...props} item={{...item, to: rewrittenTo}} />
        );
      }
    }
  }

  return <FooterLinkItem {...props} />;
}
