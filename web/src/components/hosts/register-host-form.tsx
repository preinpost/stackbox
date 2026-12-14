import { Checkbox } from "@base-ui/react/checkbox";
import { Input } from "@base-ui/react/input";
import { Radio } from "@base-ui/react/radio";
import { RadioGroup } from "@base-ui/react/radio-group";
import { useMutation } from "@tanstack/react-query";
import {
  Check,
  Fingerprint,
  KeyRound,
  LoaderCircle,
  Plus,
  RefreshCw,
  Upload,
} from "lucide-react";
import { useRef, useState } from "react";
import { api, type RemoteHost } from "../../api/client";
import { Button, ErrorNotice, Modal } from "../ui";

export function RegisterHostForm({
  host,
  onPending,
  close,
  onRegistered,
}: {
  host?: RemoteHost;
  onPending: (value: boolean) => void;
  close: () => void;
  onRegistered: (host: RemoteHost) => Promise<void>;
}) {
  const [id, setId] = useState(host?.id ?? "");
  const [address, setAddress] = useState(host?.address ?? "");
  const [port, setPort] = useState(String(host?.port ?? 22));
  const [username, setUsername] = useState(host?.username ?? "");
  const [method, setMethod] = useState<"password" | "private_key">(
    "private_key",
  );
  const [secret, setSecret] = useState("");
  const [keyFile, setKeyFile] = useState("");
  const keyInput = useRef<HTMLInputElement>(null);
  const [passphrase, setPassphrase] = useState("");
  const [verified, setVerified] = useState(false);
  const [pending, setPending] = useState(false);
  const [testing, setTesting] = useState(false);
  const [testResult, setTestResult] = useState("");
  const [error, setError] = useState<unknown>();
  const fingerprint = useMutation({
    mutationFn: () => api.fingerprint(address.trim(), Number(port)),
  });
  const resetFingerprint = () => {
    fingerprint.reset();
    setVerified(false);
    setTestResult("");
  };
  const credentials = () =>
    method === "password"
      ? { method, password: secret }
      : { method, private_key: secret, passphrase: passphrase || null };
  const canTest =
    !!username &&
    !!secret &&
    verified &&
    !!fingerprint.data &&
    !fingerprint.isPending &&
    !pending &&
    !testing;
  const canRegister =
    /^[a-z0-9](?:[a-z0-9-]{0,46}[a-z0-9])?$/.test(id) &&
    !!username &&
    !!secret &&
    verified &&
    !!fingerprint.data &&
    !fingerprint.isPending &&
    !pending;
  const submit = async (event: React.FormEvent) => {
    event.preventDefault();
    if (!canRegister || !fingerprint.data) return;
    setError(undefined);
    setPending(true);
    onPending(true);
    // Credential requests intentionally bypass mutation/query caches. No browser persistence.
    try {
      const saved = await (
        host
          ? (body: Parameters<typeof api.registerHost>[0]) =>
              api.updateHostCredentials(host.id, body)
          : api.registerHost
      )({
        id,
        address: address.trim(),
        port: Number(port),
        username,
        fingerprint: fingerprint.data.fingerprint,
        credentials: credentials(),
      });
      setSecret("");
      setPassphrase("");
      await onRegistered(saved);
      close();
    } catch (e) {
      setError(e);
    } finally {
      setSecret("");
      setPassphrase("");
      setPending(false);
      onPending(false);
    }
  };
  return (
    <Modal
      title={host ? `${host.id} 인증 정보 변경` : "원격 호스트 등록"}
      description="먼저 서버 지문을 확인한 뒤 SSH 인증 정보를 입력하세요."
      closeDisabled={pending || testing || fingerprint.isPending}
    >
      <form onSubmit={(event) => void submit(event)} autoComplete="off">
        <div className="modal-body space-y-5">
          <div className="grid grid-cols-[1fr_95px] gap-3">
            <label className="field">
              <span>서버 IP 또는 호스트명</span>
              <Input
                className="input"
                value={address}
                required
                maxLength={253}
                disabled={pending || fingerprint.isPending || !!host}
                placeholder="10.0.0.21"
                onValueChange={(value) => {
                  setAddress(value);
                  resetFingerprint();
                }}
              />
            </label>
            <label className="field">
              <span>SSH 포트</span>
              <Input
                className="input"
                type="number"
                min={1}
                max={65535}
                required
                value={port}
                disabled={pending || fingerprint.isPending || !!host}
                onValueChange={(value) => {
                  setPort(value);
                  resetFingerprint();
                }}
              />
            </label>
          </div>
          <Button
            type="button"
            disabled={
              !address.trim() ||
              !Number.isInteger(Number(port)) ||
              Number(port) < 1 ||
              Number(port) > 65535 ||
              pending ||
              fingerprint.isPending
            }
            onClick={() => {
              setVerified(false);
              fingerprint.mutate();
            }}
          >
            <Fingerprint size={16} />
            {fingerprint.isPending ? "지문 조회 중…" : "서버 지문 조회"}
          </Button>
          {fingerprint.error && <ErrorNotice error={fingerprint.error} />}
          {fingerprint.data && (
            <div className="remote-key-confirm">
              <span className="field-label">
                확인되지 않은 서버 지문 · {fingerprint.data.algorithm}
              </span>
              <code>{fingerprint.data.fingerprint}</code>
              <p className="field-hint">
                서버 콘솔 등 신뢰할 수 있는 경로에서 확인한 지문과 비교하세요.
                이 조회 자체는 서버 신원을 보장하지 않습니다.
              </p>
              <label className="flex items-start gap-2 text-xs">
                <Checkbox.Root
                  className="checkbox"
                  checked={verified}
                  disabled={pending}
                  onCheckedChange={(value) => setVerified(value)}
                >
                  <Checkbox.Indicator>
                    <Check size={14} />
                  </Checkbox.Indicator>
                </Checkbox.Root>
                <span>신뢰할 수 있는 서버 지문과 일치함을 확인했습니다.</span>
              </label>
            </div>
          )}
          <div className="grid grid-cols-2 gap-3">
            <label className="field">
              <span>호스트 ID</span>
              <Input
                className="input"
                value={id}
                required
                maxLength={48}
                pattern="[a-z0-9]([a-z0-9-]{0,46}[a-z0-9])?"
                disabled={pending || !!host}
                placeholder="worker-01"
                onValueChange={setId}
              />
              <small>영문 소문자·숫자·하이픈, 최대 48자</small>
            </label>
            <label className="field">
              <span>SSH 사용자</span>
              <Input
                className="input"
                value={username}
                required
                maxLength={64}
                pattern="[a-zA-Z0-9_.-]+"
                disabled={pending || !!host}
                placeholder="ubuntu"
                onValueChange={setUsername}
              />
            </label>
          </div>
          <div>
            <span className="field-label" id="ssh-auth-label">
              인증 방식
            </span>
            <RadioGroup
              value={method}
              onValueChange={(value) => {
                setMethod(value as typeof method);
                setSecret("");
                setKeyFile("");
                setPassphrase("");
                setTestResult("");
              }}
              aria-labelledby="ssh-auth-label"
              disabled={pending}
              className="flex gap-5"
            >
              {[
                { value: "private_key", label: "SSH 키" },
                { value: "password", label: "비밀번호" },
              ].map((item) => (
                <label
                  key={item.value}
                  className="flex items-center gap-2 text-xs"
                >
                  <Radio.Root value={item.value} className="radio">
                    <Radio.Indicator className="radio-indicator" />
                  </Radio.Root>
                  {item.label}
                </label>
              ))}
            </RadioGroup>
          </div>
          {method === "private_key" ? (
            <>
              <label className="field">
                <span className="flex items-center justify-between gap-2">
                  SSH 개인 키
                  <button
                    type="button"
                    className="text-link"
                    disabled={pending || testing}
                    onClick={() => keyInput.current?.click()}
                  >
                    <Upload size={15} />
                    파일 선택
                  </button>
                </span>
                <input
                  ref={keyInput}
                  type="file"
                  className="sr-only"
                  aria-label="SSH 개인 키 파일"
                  disabled={pending || testing}
                  onChange={(event) => {
                    const file = event.target.files?.[0];
                    event.target.value = "";
                    if (!file) return;
                    if (file.size > 65536) {
                      setError(
                        new Error("개인 키 파일은 64KB를 넘을 수 없습니다."),
                      );
                      return;
                    }
                    void file.text().then(
                      (text) => {
                        setSecret(text.replace(/\r\n/g, "\n"));
                        setKeyFile(file.name);
                        setTestResult("");
                        setError(undefined);
                      },
                      () =>
                        setError(new Error("개인 키 파일을 읽지 못했습니다.")),
                    );
                  }}
                />
                <textarea
                  className="input remote-key-input"
                  required
                  value={secret}
                  maxLength={65536}
                  disabled={pending || testing}
                  spellCheck={false}
                  placeholder="-----BEGIN OPENSSH PRIVATE KEY-----"
                  onChange={(e) => {
                    setSecret(e.target.value);
                    setKeyFile("");
                    setTestResult("");
                  }}
                />
                <small>
                  {keyFile
                    ? `${keyFile} 파일을 불러왔습니다. 직접 고쳐도 됩니다.`
                    : "키 파일을 선택하거나 내용을 붙여넣으세요."}
                </small>
              </label>
              <label className="field">
                <span>
                  키 암호 <span className="optional">선택</span>
                </span>
                <Input
                  className="input"
                  type="password"
                  value={passphrase}
                  maxLength={4096}
                  disabled={pending}
                  autoComplete="new-password"
                  onValueChange={setPassphrase}
                />
              </label>
            </>
          ) : (
            <label className="field">
              <span>SSH 비밀번호</span>
              <Input
                className="input"
                type="password"
                value={secret}
                required
                maxLength={4096}
                disabled={pending}
                autoComplete="new-password"
                onValueChange={setSecret}
              />
            </label>
          )}
          <p className="field-hint flex items-start gap-2">
            <KeyRound size={16} className="shrink-0 mt-0.5" />
            인증 정보는 Coordinator에서 암호화해 보관합니다. 브라우저 저장소에
            저장하거나 조회 응답으로 반환하지 않습니다.
          </p>
          {testResult && (
            <p className="field-hint" role="status">
              접속되었습니다. {testResult}
            </p>
          )}
          {error ? <ErrorNotice error={error} /> : null}
        </div>
        <div className="modal-footer">
          <span className="field-hint">
            {host
              ? "변경 후 점검과 환경 준비를 다시 실행합니다."
              : "등록 후 점검과 환경 준비(msb·커널·에이전트 설치)를 시작합니다."}
          </span>
          <div className="flex gap-2">
            <Button
              type="button"
              disabled={!canTest}
              onClick={() => {
                if (!fingerprint.data) return;
                setTesting(true);
                setError(undefined);
                setTestResult("");
                onPending(true);
                void api
                  .testConnection({
                    id: id || "probe",
                    address: address.trim(),
                    port: Number(port),
                    username,
                    fingerprint: fingerprint.data.fingerprint,
                    credentials: credentials(),
                  })
                  .then((result) => setTestResult(result.identity))
                  .catch(setError)
                  .finally(() => {
                    setTesting(false);
                    onPending(false);
                  });
              }}
            >
              {testing ? (
                <LoaderCircle size={16} className="animate-spin" />
              ) : (
                <RefreshCw size={16} />
              )}
              {testing ? "접속 확인 중" : "접속 테스트"}
            </Button>
            <Button
              type="submit"
              variant="primary"
              disabled={!canRegister || testing}
            >
              {pending ? (
                <LoaderCircle size={16} className="animate-spin" />
              ) : (
                <Plus size={16} />
              )}
              {host ? "인증 정보 저장" : "호스트 등록"}
            </Button>
          </div>
        </div>
      </form>
    </Modal>
  );
}
