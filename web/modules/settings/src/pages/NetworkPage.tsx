import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { apiErrorText, useApiClient } from "@nastra/api";
import { Badge, Button, Switch, cn, toast, type BadgeTone } from "@nastra/ui";
import { formatTimestamp } from "../format";
import type {
  Certificate,
  CertificateList,
  FirewallStatus,
  NetworkInterface,
  ProxySettings,
  TlsListenerSlot,
  TlsStatus,
} from "../types";
import { Empty, Loading, Row, Section, Table, Unavailable } from "../ui";

// Nastra does not do DDNS (docs/design.md): the network section covers
// interfaces, firewall, certificates/TLS and proxy only.

const LINK_TONES: Record<string, BadgeTone> = {
  up: "success",
  down: "muted",
  unknown: "warning",
};

const LISTENER_TONES: Record<string, BadgeTone> = {
  running: "success",
  disabled: "muted",
  error: "danger",
};

const INPUT_CLASS =
  "h-7 rounded-nui-sm border border-nui-border bg-nui-surface-muted px-2 text-xs text-nui-text outline-none";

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

/** Expiry badge: expired → danger, within 30 days → warning, otherwise success. */
function expiryTone(days: number): BadgeTone {
  if (days <= 0) return "danger";
  if (days <= 30) return "warning";
  return "success";
}

function ListenerRow({ label, slot }: { label: string; slot: TlsListenerSlot }) {
  const { t } = useTranslation();
  return (
    <Row>
      <td>{label}</td>
      <td className="font-mono text-zinc-500">{slot.addr}</td>
      <td>
        <Badge tone={LISTENER_TONES[slot.state] ?? "muted"}>
          {t(`settings.network.tls.listenerState.${slot.state}`, { defaultValue: slot.state })}
        </Badge>
        {slot.error && (
          <span className="mt-0.5 block break-all text-[10px] text-red-500">{slot.error}</span>
        )}
      </td>
    </Row>
  );
}

function CertificatesPanel() {
  const { t } = useTranslation();
  const api = useApiClient();
  const queryClient = useQueryClient();
  const [confirmRegenerate, setConfirmRegenerate] = useState(false);
  const [importOpen, setImportOpen] = useState(false);
  const [certPem, setCertPem] = useState("");
  const [keyPem, setKeyPem] = useState("");

  const certQuery = useQuery({
    queryKey: ["network", "certificates"],
    queryFn: ({ signal }) =>
      api.get<CertificateList>("/api/v1/network/certificates", undefined, signal),
  });
  const tlsQuery = useQuery({
    queryKey: ["network", "tls"],
    queryFn: ({ signal }) => api.get<TlsStatus>("/api/v1/network/tls", undefined, signal),
  });

  const cert: Certificate | undefined =
    certQuery.data?.certificates[0] ?? tlsQuery.data?.certificate;
  const tls = tlsQuery.data;
  const httpsOnTls = typeof window !== "undefined" && window.location.protocol === "https:";

  function refreshCertState() {
    void queryClient.invalidateQueries({ queryKey: ["network", "certificates"] });
    void queryClient.invalidateQueries({ queryKey: ["network", "tls"] });
  }

  const tlsMutation = useMutation({
    mutationFn: (body: { https_enabled?: boolean; redirect_enabled?: boolean }) =>
      api.request<TlsStatus>("/api/v1/network/tls", { method: "PUT", body }),
    onSuccess: (status) => {
      queryClient.setQueryData(["network", "tls"], status);
      toast.success(t("settings.network.tls.saved"));
    },
    onError: (error) => toast.error(apiErrorText(error, t)),
  });

  const selfSignedMutation = useMutation({
    mutationFn: (regenerate: boolean) =>
      api.post<{ ok: boolean; certificate: Certificate }>(
        "/api/v1/network/certificates/self-signed",
        regenerate ? { regenerate: true } : {},
      ),
    onSuccess: (_result, regenerate) => {
      setConfirmRegenerate(false);
      refreshCertState();
      toast.success(
        t(
          regenerate
            ? "settings.network.tls.regenerated"
            : "settings.network.tls.restored",
        ),
      );
    },
    onError: (error) => toast.error(apiErrorText(error, t)),
  });

  const importMutation = useMutation({
    mutationFn: (body: { cert: string; key: string }) =>
      api.post<{ ok: boolean; certificate: Certificate }>(
        "/api/v1/network/certificates/import",
        body,
      ),
    onSuccess: () => {
      setImportOpen(false);
      setCertPem("");
      setKeyPem("");
      refreshCertState();
      toast.success(t("settings.network.tls.imported"));
    },
    onError: (error) => toast.error(apiErrorText(error, t)),
  });

  async function downloadCa() {
    try {
      const response = await fetch(`${api.baseUrl}/api/v1/network/certificates/ca`, {
        credentials: "include",
      });
      if (!response.ok) throw new Error(String(response.status));
      const blob = await response.blob();
      const url = URL.createObjectURL(blob);
      const link = document.createElement("a");
      link.href = url;
      link.download = "nastra-device-ca.crt";
      document.body.appendChild(link);
      link.click();
      link.remove();
      URL.revokeObjectURL(url);
    } catch {
      toast.error(t("settings.network.tls.downloadFailed"));
    }
  }

  function submitImport() {
    if (!certPem.trim() || !keyPem.trim()) {
      toast.error(t("settings.network.tls.importInvalid"));
      return;
    }
    importMutation.mutate({ cert: certPem, key: keyPem });
  }

  const pending =
    tlsMutation.isPending || selfSignedMutation.isPending || importMutation.isPending;

  return (
    <Section title={t("settings.network.tls.title")} description={t("settings.network.tls.description")}>
      {tlsQuery.isPending && <Loading />}
      {tlsQuery.isError && (
        <Unavailable error={tlsQuery.error} onRetry={() => void tlsQuery.refetch()} />
      )}
      {tls && (
        <div className="space-y-3 text-xs">
          <div className="space-y-2">
            <div className="flex flex-wrap items-center gap-2">
              <Switch
                checked={tls.https_enabled}
                disabled={pending}
                label={t("settings.network.tls.https")}
                onChange={(next) => tlsMutation.mutate({ https_enabled: next })}
              />
              <span>{t("settings.network.tls.https")}</span>
              <span className="font-mono text-zinc-500">:{tls.https_port}</span>
            </div>
            <p className="text-zinc-500">
              {httpsOnTls
                ? t("settings.network.tls.httpsHintOnTls", { httpPort: tls.http_port })
                : t("settings.network.tls.httpsHint", {
                    httpPort: tls.http_port,
                    httpsPort: tls.https_port,
                  })}
            </p>

            <div className="flex flex-wrap items-center gap-2">
              <Switch
                checked={tls.redirect_enabled}
                disabled={pending || !tls.https_enabled}
                label={t("settings.network.tls.redirect")}
                onChange={(next) => tlsMutation.mutate({ redirect_enabled: next })}
              />
              <span>{t("settings.network.tls.redirect")}</span>
              {!tls.https_enabled && (
                <span className="text-zinc-400">{t("settings.network.tls.redirectNeedsHttps")}</span>
              )}
            </div>
            <p className="text-zinc-500">{t("settings.network.tls.redirectHint")}</p>
          </div>

          <Table
            head={[
              t("settings.network.tls.listeners"),
              t("settings.network.tls.col.addr"),
              t("settings.network.tls.col.state"),
            ]}
          >
            <ListenerRow label={t("settings.network.tls.listener.https")} slot={tls.listeners.https} />
            <ListenerRow
              label={t("settings.network.tls.listener.redirectHttp")}
              slot={tls.listeners.redirect_http}
            />
            <ListenerRow
              label={t("settings.network.tls.listener.redirectHttps")}
              slot={tls.listeners.redirect_https}
            />
          </Table>

          <div className="space-y-2 border-t border-zinc-100 pt-3 dark:border-zinc-800">
            <div className="flex flex-wrap items-center gap-2">
              <h4 className="text-xs font-medium">{t("settings.network.tls.certTitle")}</h4>
              {cert && (
                <Badge tone={cert.source === "imported" ? "default" : "success"}>
                  {cert.source === "imported"
                    ? t("settings.network.tls.sourceImported")
                    : t("settings.network.tls.sourceSelfSigned")}
                </Badge>
              )}
            </div>

            {certQuery.isPending && !cert && <Loading />}
            {certQuery.isError && !cert && (
              <Unavailable
                error={certQuery.error}
                onRetry={() => void certQuery.refetch()}
              />
            )}

            {cert && (
              <>
                <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1.5">
                  <dt className="text-zinc-500">{t("settings.network.tls.domain")}</dt>
                  <dd className="font-mono">{cert.domain}</dd>
                  <dt className="text-zinc-500">{t("settings.network.tls.issuer")}</dt>
                  <dd className="break-all font-mono">{cert.issuer}</dd>
                  <dt className="text-zinc-500">{t("settings.network.tls.expires")}</dt>
                  <dd className="flex flex-wrap items-center gap-2">
                    <span className="font-mono">{formatTimestamp(cert.expires_at)}</span>
                    <Badge tone={expiryTone(cert.days_left)}>
                      {cert.days_left <= 0
                        ? t("settings.network.tls.expired")
                        : t("settings.network.tls.daysLeft", { days: cert.days_left })}
                    </Badge>
                  </dd>
                  <dt className="text-zinc-500">{t("settings.network.tls.autoRenew")}</dt>
                  <dd className="text-zinc-600 dark:text-zinc-400">
                    {cert.auto_renew
                      ? t("settings.network.tls.autoRenewYes")
                      : t("settings.network.tls.autoRenewNo")}
                  </dd>
                  {cert.dns_names.length > 0 && (
                    <>
                      <dt className="text-zinc-500">{t("settings.network.tls.dnsNames")}</dt>
                      <dd className="break-all font-mono text-zinc-600 dark:text-zinc-400">
                        {cert.dns_names.join(", ")}
                      </dd>
                    </>
                  )}
                  {cert.ip_addresses.length > 0 && (
                    <>
                      <dt className="text-zinc-500">{t("settings.network.tls.ipAddresses")}</dt>
                      <dd className="break-all font-mono text-zinc-600 dark:text-zinc-400">
                        {cert.ip_addresses.join(", ")}
                      </dd>
                    </>
                  )}
                  {cert.ca_fingerprint && (
                    <>
                      <dt className="text-zinc-500">{t("settings.network.tls.caFingerprint")}</dt>
                      <dd className="break-all font-mono text-[11px] text-zinc-500">
                        {cert.ca_fingerprint}
                      </dd>
                    </>
                  )}
                </dl>

                {cert.ca_fingerprint && (
                  <p className="text-[11px] text-zinc-500">{t("settings.network.tls.caHelp")}</p>
                )}

                <div className="flex flex-wrap items-center gap-2">
                  {cert.ca_fingerprint && (
                    <Button size="sm" variant="secondary" onClick={() => void downloadCa()}>
                      {t("settings.network.tls.downloadCa")}
                    </Button>
                  )}
                  <Button
                    size="sm"
                    variant="secondary"
                    disabled={pending}
                    onClick={() => setConfirmRegenerate(true)}
                  >
                    {t("settings.network.tls.regenerate")}
                  </Button>
                  {cert.source === "imported" && (
                    <Button
                      size="sm"
                      variant="secondary"
                      disabled={pending}
                      onClick={() => selfSignedMutation.mutate(false)}
                    >
                      {t("settings.network.tls.restoreSelfSigned")}
                    </Button>
                  )}
                  <Button
                    size="sm"
                    variant="ghost"
                    disabled={pending}
                    onClick={() => setImportOpen((open) => !open)}
                  >
                    {importOpen
                      ? t("settings.network.tls.importClose")
                      : t("settings.network.tls.importOpen")}
                  </Button>
                </div>

                {confirmRegenerate && (
                  <div className="space-y-2 rounded-md border border-zinc-200 p-2.5 dark:border-zinc-700">
                    <p className="text-zinc-600 dark:text-zinc-400">
                      {t("settings.network.tls.regenerateConfirm")}
                    </p>
                    <div className="flex items-center gap-2">
                      <Button
                        size="sm"
                        disabled={pending}
                        onClick={() => selfSignedMutation.mutate(true)}
                      >
                        {t("settings.network.tls.regenerateConfirmButton")}
                      </Button>
                      <Button
                        size="sm"
                        variant="ghost"
                        disabled={pending}
                        onClick={() => setConfirmRegenerate(false)}
                      >
                        {t("settings.network.tls.regenerateCancel")}
                      </Button>
                    </div>
                  </div>
                )}

                {importOpen && (
                  <div className="space-y-2 rounded-md border border-zinc-200 p-2.5 dark:border-zinc-700">
                    <label className="block space-y-1">
                      <span className="text-zinc-500">{t("settings.network.tls.importCert")}</span>
                      <textarea
                        className={cn(INPUT_CLASS, "h-24 w-full resize-y py-1.5 font-mono text-[11px]")}
                        placeholder={t("settings.network.tls.importCertPlaceholder")}
                        value={certPem}
                        disabled={pending}
                        onChange={(event) => setCertPem(event.target.value)}
                        spellCheck={false}
                      />
                    </label>
                    <label className="block space-y-1">
                      <span className="text-zinc-500">{t("settings.network.tls.importKey")}</span>
                      <textarea
                        className={cn(INPUT_CLASS, "h-24 w-full resize-y py-1.5 font-mono text-[11px]")}
                        placeholder={t("settings.network.tls.importKeyPlaceholder")}
                        value={keyPem}
                        disabled={pending}
                        onChange={(event) => setKeyPem(event.target.value)}
                        spellCheck={false}
                      />
                    </label>
                    <div className="flex items-center gap-2">
                      <Button size="sm" disabled={pending} onClick={submitImport}>
                        {t("settings.network.tls.importSubmit")}
                      </Button>
                      <Button
                        size="sm"
                        variant="ghost"
                        disabled={pending}
                        onClick={() => setImportOpen(false)}
                      >
                        {t("settings.network.tls.regenerateCancel")}
                      </Button>
                    </div>
                  </div>
                )}
              </>
            )}
          </div>
        </div>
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

/** 网络: interfaces/addresses/VLANs, firewall, certificates/TLS, proxy. No DDNS. */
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
