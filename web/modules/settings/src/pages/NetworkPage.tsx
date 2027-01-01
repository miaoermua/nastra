import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { useApiClient } from "@nastra/api";
import { Badge, type BadgeTone } from "@nastra/ui";
import { formatTimestamp } from "../format";
import type {
  Certificate,
  FirewallStatus,
  NetworkInterface,
  ProxySettings,
} from "../types";
import { Empty, Loading, Row, Section, Table, Unavailable } from "../ui";

// Nastra does not do DDNS (docs/design.md): the network section covers
// interfaces, firewall, certificates and proxy only.

const LINK_TONES: Record<string, BadgeTone> = {
  up: "success",
  down: "muted",
  unknown: "warning",
};

function InterfacesPanel() {
  const { t } = useTranslation();
  const api = useApiClient();
  const query = useQuery({
    queryKey: ["network", "interfaces"],
    queryFn: ({ signal }) =>
      api.get<{ interfaces: NetworkInterface[] }>(
        "/api/v1/network/interfaces",
        undefined,
        signal,
      ),
  });
  const interfaces = query.data?.interfaces ?? [];

  return (
    <Section title={t("settings.network.interfaces")}>
      {query.isPending && <Loading />}
      {query.isError && <Unavailable error={query.error} onRetry={() => void query.refetch()} />}
      {query.data && interfaces.length === 0 && <Empty />}
      {interfaces.length > 0 && (
        <Table head={[
          t("settings.network.col.interface"),
          t("settings.network.col.state"),
          t("settings.network.col.address"),
          t("settings.network.col.vlans"),
        ]}>
          {interfaces.map((iface) => (
            <Row key={iface.name}>
              <td>
                <span className="font-mono">{iface.name}</span>
                {iface.mac && (
                  <span className="block font-mono text-[10px] text-zinc-400">{iface.mac}</span>
                )}
              </td>
              <td>
                <Badge tone={LINK_TONES[iface.state] ?? "muted"}>
                  {t(`settings.network.linkState.${iface.state}`, { defaultValue: iface.state })}
                </Badge>
              </td>
              <td className="font-mono text-zinc-600 dark:text-zinc-400">
                {iface.addresses.length === 0 ? (
                  "—"
                ) : (
                  <span className="grid gap-0.5">
                    {iface.ipv4.length > 0 && (
                      <span>
                        {t("settings.network.ipv4")}: {iface.ipv4.join(", ")}
                      </span>
                    )}
                    {iface.ipv6.length > 0 && (
                      <span className="break-all">
                        {t("settings.network.ipv6")}: {iface.ipv6.join(", ")}
                      </span>
                    )}
                  </span>
                )}
              </td>
              <td className="font-mono text-zinc-500">
                {iface.vlans.length > 0
                  ? iface.vlans.map((vlan) => `${vlan.name} (${vlan.id})`).join(", ")
                  : "—"}
              </td>
            </Row>
          ))}
        </Table>
      )}
    </Section>
  );
}

function FirewallPanel() {
  const { t } = useTranslation();
  const api = useApiClient();
  const query = useQuery({
    queryKey: ["network", "firewall"],
    queryFn: ({ signal }) =>
      api.get<FirewallStatus>("/api/v1/network/firewall", undefined, signal),
  });

  return (
    <Section
      title={t("settings.network.firewall")}
      description={
        query.data ? t("settings.network.firewallBackend", { backend: query.data.backend }) : undefined
      }
    >
      {query.isPending && <Loading />}
      {query.isError && <Unavailable error={query.error} onRetry={() => void query.refetch()} />}
      {query.data && query.data.rules.length === 0 && <Empty />}
      {query.data && query.data.rules.length > 0 && (
        <Table head={[
          t("settings.network.col.rule"),
          t("settings.network.col.port"),
          t("settings.network.col.protocol"),
          t("settings.network.col.allowed"),
        ]}>
          {query.data.rules.map((rule) => (
            <Row key={rule.name}>
              <td>{rule.name}</td>
              <td className="font-mono">{rule.port ?? "—"}</td>
              <td className="font-mono">{rule.protocol ?? "—"}</td>
              <td>
                <Badge tone={rule.allowed ? "success" : "muted"}>
                  {rule.allowed
                    ? t("settings.network.allowed")
                    : t("settings.network.blocked")}
                </Badge>
              </td>
            </Row>
          ))}
        </Table>
      )}
    </Section>
  );
}

function CertificatesPanel() {
  const { t } = useTranslation();
  const api = useApiClient();
  const query = useQuery({
    queryKey: ["network", "certificates"],
    queryFn: ({ signal }) =>
      api.get<{ certificates: Certificate[] }>(
        "/api/v1/network/certificates",
        undefined,
        signal,
      ),
  });
  const certificates = query.data?.certificates ?? [];

  return (
    <Section title={t("settings.network.certificates")}>
      {query.isPending && <Loading />}
      {query.isError && <Unavailable error={query.error} onRetry={() => void query.refetch()} />}
      {query.data && certificates.length === 0 && <Empty />}
      {certificates.length > 0 && (
        <Table head={[
          t("settings.network.col.domain"),
          t("settings.network.col.issuer"),
          t("settings.network.col.expires"),
          t("settings.network.col.renewal"),
        ]}>
          {certificates.map((cert) => (
            <Row key={cert.domain}>
              <td className="font-mono">{cert.domain}</td>
              <td>{cert.issuer}</td>
              <td className="font-mono">{formatTimestamp(cert.expires_at)}</td>
              <td>
                <Badge tone={cert.auto_renew ? "success" : "muted"}>
                  {cert.acme
                    ? t("settings.network.acme")
                    : cert.auto_renew
                      ? t("settings.network.autoRenew")
                      : t("settings.network.manual")}
                </Badge>
              </td>
            </Row>
          ))}
        </Table>
      )}
    </Section>
  );
}

function ProxyPanel() {
  const { t } = useTranslation();
  const api = useApiClient();
  const query = useQuery({
    queryKey: ["network", "proxy"],
    queryFn: ({ signal }) =>
      api.get<ProxySettings>("/api/v1/network/proxy", undefined, signal),
  });

  return (
    <Section title={t("settings.network.proxy")}>
      {query.isPending && <Loading />}
      {query.isError && <Unavailable error={query.error} onRetry={() => void query.refetch()} />}
      {query.data && (
        <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1.5 text-xs">
          <dt className="text-zinc-500">HTTP</dt>
          <dd className="font-mono">{query.data.http_proxy ?? "—"}</dd>
          <dt className="text-zinc-500">HTTPS</dt>
          <dd className="font-mono">{query.data.https_proxy ?? "—"}</dd>
          <dt className="text-zinc-500">NO_PROXY</dt>
          <dd className="font-mono">{query.data.no_proxy.join(", ") || "—"}</dd>
        </dl>
      )}
    </Section>
  );
}

/** 网络: interfaces/addresses/VLANs, firewall, certificates, proxy. No DDNS. */
export default function NetworkPage() {
  const { t } = useTranslation();
  return (
    <>
      <h2 className="text-sm font-semibold">{t("settings.network.title")}</h2>
      <InterfacesPanel />
      <FirewallPanel />
      <CertificatesPanel />
      <ProxyPanel />
    </>
  );
}
