# Registering googlehealth with Google Cloud

The Google Health API is reached through an OAuth client in your own Google
Cloud project. Nothing here costs money. `googlehealth registration`
prints the same in short (`--json`: `registration/v2`).

## 1. A project and the API

In the [Google Cloud console](https://console.cloud.google.com), pick or
create a project, then enable **Google Health API**
(`health.googleapis.com`) under APIs & Services, Library. With `gcloud`:

```sh
gcloud services enable health.googleapis.com --project <PROJECT>
```

## 2. The consent screen

Under Google Auth Platform:

- **Branding**: an app name and your support email.
- **Audience**: user type **External**. Publishing status **In
  production** keeps sign-ins working; **Testing** ends every sign-in after
  7 days and admits only listed test users. An unverified app in production
  admits up to 100 people, each of whom sees an "unverified app" page and
  continues through Advanced.
- **Data access**: add these scopes (each is read-only):

| Scope | Reads |
|---|---|
| `https://www.googleapis.com/auth/googlehealth.sleep.readonly` | Sleep sessions and stages |
| `https://www.googleapis.com/auth/googlehealth.health_metrics_and_measurements.readonly` | Heart rate, resting heart rate, HRV, SpO2, breathing rate, skin temperature, weight, body fat |
| `https://www.googleapis.com/auth/googlehealth.activity_and_fitness.readonly` | Steps, distance, floors, calories, active minutes, Active Zone Minutes, exercise, VO2 max |
| `https://www.googleapis.com/auth/googlehealth.ecg.readonly` | ECG results |
| `https://www.googleapis.com/auth/googlehealth.irn.readonly` | Irregular rhythm notifications |

Google lists most of these as restricted. Verification, which includes a
paid security assessment, is needed only to pass 100 people.

## 3. The client

Under Clients, **Create client**, type **Desktop app**, any name. Download
its JSON, then:

```sh
googlehealth auth set-client --json-stdin < ~/Downloads/client_secret_XXXX.json
rm ~/Downloads/client_secret_XXXX.json
```

The client id goes to the config; the secret goes to the vault. A Desktop
client accepts a loopback redirect (`http://127.0.0.1:<any port>`) without
registering it.

## 4. Each person

Each Google account must be set up in the Google Health (formerly Fitbit)
phone app with its device. Then:

```sh
googlehealth profiles add adult1
googlehealth auth login --profile adult1 --label "Adult 1"
```

The consent page lists the five categories; one left unchecked is skipped
in exports and shown in `auth status`. Sign in again to grant it later.
